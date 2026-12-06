//! DDS texture headers and decoding for the explicit texture preview.

use gpui_kit::{FocusHandle, RenderImage};
use image_dds::{
    ImageFormat,
    ddsfile::{Caps2, Dds},
    image::{Frame, RgbaImage},
};
use std::{
    io::Cursor,
    path::{Path, PathBuf},
    sync::Arc,
};
use vice_core::Project;

/// Bytes needed to read a DDS header: the magic, the 124-byte header, and the
/// optional 20-byte DX10 header.
pub const DDS_HEADER_BYTES: usize = 148;
/// A texture larger than this stays out of the preview.
pub const MAX_TEXTURE_BYTES: u64 = 128 * 1024 * 1024;
/// Decoded RGBA stays bounded even when the stored DDS is within the byte cap.
pub const MAX_DECODED_PIXELS: u64 = 128 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DdsInfo {
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub mipmaps: u32,
    pub array_layers: u32,
    pub cubemap: bool,
    pub format: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DdsHeader {
    Info(DdsInfo),
    /// The magic is DDS but the header is shorter than 128 bytes.
    Incomplete,
    /// The header is present but ddsfile could not read it.
    Invalid,
}

/// Reads a DDS header from the first bytes of a file. `None` means the bytes
/// are not a DDS file.
pub fn parse_dds_header(head: &[u8]) -> Option<DdsHeader> {
    if !head.starts_with(b"DDS ") {
        return None;
    }
    if head.len() < 128 {
        return Some(DdsHeader::Incomplete);
    }
    match Dds::read(Cursor::new(head)) {
        Ok(dds) => Some(DdsHeader::Info(info_from_dds(&dds))),
        Err(_) => Some(DdsHeader::Invalid),
    }
}

fn info_from_dds(dds: &Dds) -> DdsInfo {
    DdsInfo {
        width: dds.get_width(),
        height: dds.get_height(),
        depth: dds.get_depth(),
        mipmaps: dds.get_num_mipmap_levels().max(1),
        array_layers: dds.get_num_array_layers().max(1),
        cubemap: dds.header.caps2.contains(Caps2::CUBEMAP),
        format: format_name(dds),
    }
}

fn format_name(dds: &Dds) -> String {
    match image_dds::dds_image_format(dds) {
        Ok(format) => match format {
            ImageFormat::BC1RgbaUnorm => "BC1 (DXT1)".into(),
            ImageFormat::BC1RgbaUnormSrgb => "BC1 (DXT1, sRGB)".into(),
            ImageFormat::BC2RgbaUnorm => "BC2 (DXT3)".into(),
            ImageFormat::BC2RgbaUnormSrgb => "BC2 (DXT3, sRGB)".into(),
            ImageFormat::BC3RgbaUnorm => "BC3 (DXT5)".into(),
            ImageFormat::BC3RgbaUnormSrgb => "BC3 (DXT5, sRGB)".into(),
            ImageFormat::BC4RUnorm => "BC4".into(),
            ImageFormat::BC4RSnorm => "BC4 SNORM".into(),
            ImageFormat::BC5RgUnorm => "BC5".into(),
            ImageFormat::BC5RgSnorm => "BC5 SNORM".into(),
            ImageFormat::BC6hRgbUfloat => "BC6H UF16".into(),
            ImageFormat::BC6hRgbSfloat => "BC6H SF16".into(),
            ImageFormat::BC7RgbaUnorm => "BC7".into(),
            ImageFormat::BC7RgbaUnormSrgb => "BC7 sRGB".into(),
            other => format!("{other:?}"),
        },
        Err(_) => {
            if let Some(dxgi) = dds.get_dxgi_format() {
                format!("DXGI {dxgi:?}")
            } else if let Some(d3d) = dds.get_d3d_format() {
                format!("D3D {d3d:?}")
            } else {
                "Unknown".into()
            }
        }
    }
}

/// A decoded texture in BGRA byte order, ready for GPUI's `RenderImage`.
pub struct DecodedTexture {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Decodes one mip level. `Err` is the decoder's reason and stays in English:
/// it describes a format detail, not interface text.
pub fn decode_dds(bytes: &[u8], mipmap: u32) -> Result<DecodedTexture, String> {
    let dds = Dds::read(Cursor::new(bytes)).map_err(|error| error.to_string())?;
    let layers = u64::from(dds.get_depth().max(1)) * u64::from(dds.get_num_array_layers().max(1));
    let pixels = u64::from(dds.get_width()) * u64::from(dds.get_height()) * layers;
    if pixels > MAX_DECODED_PIXELS {
        return Err("the texture dimensions are too large".into());
    }
    let image = image_dds::image_from_dds(&dds, mipmap).map_err(|error| error.to_string())?;
    let (width, height) = image.dimensions();
    let mut pixels = image.into_raw();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Ok(DecodedTexture {
        width,
        height,
        pixels,
    })
}

pub fn render_image(decoded: DecodedTexture) -> Option<Arc<RenderImage>> {
    let image = RgbaImage::from_raw(decoded.width, decoded.height, decoded.pixels)?;
    Some(Arc::new(RenderImage::new(vec![Frame::new(image)])))
}

/// Why a preview could not be decoded.
pub enum PreviewFailure {
    TooLarge,
    Read(std::io::Error),
    Decode(String),
}

/// Reads a whole DDS file on the background executor and decodes its base mip.
pub fn decode_file(project: &Project, path: &Path) -> Result<DecodedTexture, PreviewFailure> {
    let range = project
        .read_asset_range(path, 0, MAX_TEXTURE_BYTES as usize)
        .map_err(PreviewFailure::Read)?;
    if exceeds_preview_limit(range.len) {
        return Err(PreviewFailure::TooLarge);
    }
    decode_dds(&range.bytes, 0).map_err(PreviewFailure::Decode)
}

/// Exactly the limit is allowed; one byte more is not.
fn exceeds_preview_limit(len: u64) -> bool {
    len > MAX_TEXTURE_BYTES
}

/// The open texture preview. `image` and `error` are both empty while decoding.
pub struct TexturePreview {
    pub id: u64,
    pub path: PathBuf,
    pub info: DdsInfo,
    pub image: Option<Arc<RenderImage>>,
    pub error: Option<String>,
    pub focus: FocusHandle,
}

/// A DDS texture that can be written into a YTD or WTD dictionary.
pub struct DdsTexture {
    pub width: u16,
    pub height: u16,
    pub levels: u8,
    pub format: DdsTextureFormat,
    /// Pixel payload after the DDS header, including the whole mip chain.
    pub data: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DdsTextureFormat {
    Dxt1,
    Dxt3,
    Dxt5,
    Ati1,
    Ati2,
    Bc7,
    A8R8G8B8,
}

impl DdsTextureFormat {
    pub fn fourcc(self) -> u32 {
        match self {
            Self::Dxt1 => 0x3154_5844,
            Self::Dxt3 => 0x3354_5844,
            Self::Dxt5 => 0x3554_5844,
            Self::Ati1 => 0x3149_5441,
            Self::Ati2 => 0x3249_5441,
            Self::Bc7 => 0x2037_4342,
            Self::A8R8G8B8 => 21,
        }
    }

    fn block_bytes(self) -> u64 {
        match self {
            Self::Dxt1 | Self::Ati1 => 8,
            Self::Dxt3 | Self::Dxt5 | Self::Ati2 | Self::Bc7 => 16,
            Self::A8R8G8B8 => 4,
        }
    }

    /// Bytes in level zero of a texture with these dimensions.
    fn level_size(self, width: u32, height: u32) -> u64 {
        if self == Self::A8R8G8B8 {
            return u64::from(width) * u64::from(height) * 4;
        }
        let blocks = u64::from(width.div_ceil(4).max(1)) * u64::from(height.div_ceil(4).max(1));
        blocks * self.block_bytes()
    }

    fn row_pitch(self, width: u32) -> u64 {
        if self == Self::A8R8G8B8 {
            return u64::from(width) * 4;
        }
        u64::from(width.div_ceil(4).max(1)) * self.block_bytes()
    }

    fn slice_pitch(self, width: u32, height: u32) -> u64 {
        if self == Self::A8R8G8B8 {
            self.row_pitch(width) * u64::from(height)
        } else {
            self.row_pitch(width) * u64::from(height.div_ceil(4).max(1))
        }
    }

    fn mip_chain_size(self, width: u32, height: u32, levels: u8) -> Option<u64> {
        let mut total = 0u64;
        let (mut width, mut height) = (width, height);
        for _ in 0..levels {
            total = total.checked_add(self.level_size(width, height))?;
            width = (width / 2).max(1);
            height = (height / 2).max(1);
        }
        Some(total)
    }
}

impl DdsTexture {
    pub fn slice_pitch(&self) -> u64 {
        self.format
            .slice_pitch(u32::from(self.width), u32::from(self.height))
    }

    pub fn row_pitch(&self) -> u64 {
        self.format.row_pitch(u32::from(self.width))
    }

    /// The row pitch the GTA texture structure stores.
    pub fn stride(&self) -> u16 {
        (self.slice_pitch() / u64::from(self.height).max(1)).min(u64::from(u16::MAX)) as u16
    }
}

/// Reads a DDS file that will be imported into a texture dictionary. Only the
/// block-compressed formats the dictionaries can store are accepted.
pub fn parse_dds_texture(bytes: &[u8]) -> Result<DdsTexture, String> {
    if bytes.len() < 128 || !bytes.starts_with(b"DDS ") {
        return Err("the file is not a DDS texture".into());
    }
    if u32_at(bytes, 4) != 124 {
        return Err("the DDS header is invalid".into());
    }
    let height = u32_at(bytes, 12);
    let width = u32_at(bytes, 16);
    let depth = u32_at(bytes, 24);
    let mipmaps = u32_at(bytes, 28);
    let fourcc = u32_at(bytes, 84);
    let caps2 = u32_at(bytes, 112);
    if width == 0 || height == 0 || width > u32::from(u16::MAX) || height > u32::from(u16::MAX) {
        return Err("the DDS is too large".into());
    }
    let mut data_start = 128usize;
    let format = if fourcc == 0x3031_5844 {
        // "DX10": the real format and dimensions are in the extended header.
        if bytes.len() < 148 {
            return Err("the DDS header is invalid".into());
        }
        let dxgi = u32_at(bytes, 128);
        let dimension = u32_at(bytes, 132);
        let cube = u32_at(bytes, 136) & 0x4 != 0;
        let array = u32_at(bytes, 140);
        if dimension == 4 || cube || array > 1 || depth > 1 || caps2 & 0x200 != 0 {
            return Err("cubemaps and volume textures cannot be converted yet".into());
        }
        data_start = 148;
        match dxgi {
            71 => DdsTextureFormat::Dxt1,
            74 => DdsTextureFormat::Dxt3,
            77 => DdsTextureFormat::Dxt5,
            80 => DdsTextureFormat::Ati1,
            83 => DdsTextureFormat::Ati2,
            87 => DdsTextureFormat::A8R8G8B8,
            98 => DdsTextureFormat::Bc7,
            _ => return Err("this DDS format is not supported yet".into()),
        }
    } else {
        if depth > 1 || caps2 & 0x200 != 0 {
            return Err("cubemaps and volume textures cannot be converted yet".into());
        }
        if fourcc == 0 {
            let bits = u32_at(bytes, 88);
            let red = u32_at(bytes, 92);
            let green = u32_at(bytes, 96);
            let blue = u32_at(bytes, 100);
            let alpha = u32_at(bytes, 104);
            if bits == 32
                && red == 0x00FF_0000
                && green == 0x0000_FF00
                && blue == 0x0000_00FF
                && alpha == 0xFF00_0000
            {
                DdsTextureFormat::A8R8G8B8
            } else {
                return Err("this DDS format is not supported yet".into());
            }
        } else {
            match fourcc {
                0x3154_5844 => DdsTextureFormat::Dxt1,
                0x3354_5844 => DdsTextureFormat::Dxt3,
                0x3554_5844 => DdsTextureFormat::Dxt5,
                0x3149_5441 => DdsTextureFormat::Ati1,
                0x3249_5441 => DdsTextureFormat::Ati2,
                _ => return Err("this DDS format is not supported yet".into()),
            }
        }
    };
    if format == DdsTextureFormat::A8R8G8B8 && width > u32::from(u16::MAX) / 4 {
        return Err("the DDS is too large".into());
    }
    let max_levels = 1 + width.max(height).ilog2();
    let levels = mipmaps.max(1);
    if levels > max_levels || levels > u32::from(u8::MAX) {
        return Err("the DDS header is invalid".into());
    }
    let levels = levels as u8;
    let Some(expected) = format.mip_chain_size(width, height, levels) else {
        return Err("the DDS is too large".into());
    };
    let payload = &bytes[data_start..];
    if payload.len() as u64 != expected {
        return Err("the DDS mip data does not match its header".into());
    }
    Ok(DdsTexture {
        width: width as u16,
        height: height as u16,
        levels,
        format,
        data: payload.to_vec(),
    })
}

fn u32_at(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(data[offset..offset + 4].try_into().expect("four bytes"))
}

/// A 4 × 4 DXT1 texture used by the header and preview tests.
#[cfg(test)]
pub(crate) fn sample_dxt1() -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"DDS ");
    bytes.extend_from_slice(&124u32.to_le_bytes());
    bytes.extend_from_slice(&0x0008_1007u32.to_le_bytes());
    bytes.extend_from_slice(&4u32.to_le_bytes());
    bytes.extend_from_slice(&4u32.to_le_bytes());
    bytes.extend_from_slice(&8u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&1u32.to_le_bytes());
    bytes.extend_from_slice(&[0u8; 44]);
    bytes.extend_from_slice(&32u32.to_le_bytes());
    bytes.extend_from_slice(&0x4u32.to_le_bytes());
    bytes.extend_from_slice(b"DXT1");
    bytes.extend_from_slice(&[0u8; 20]);
    bytes.extend_from_slice(&0x1000u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    // One BC1 block: red, then black, with every index pointing at red.
    bytes.extend_from_slice(&0xF800u16.to_le_bytes());
    bytes.extend_from_slice(&0x0000u16.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes
}

/// A 4 × 4 uncompressed BGRA texture for the import tests.
#[cfg(test)]
pub(crate) fn sample_uncompressed() -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"DDS ");
    bytes.extend_from_slice(&124u32.to_le_bytes());
    bytes.extend_from_slice(&0x0008_1007u32.to_le_bytes());
    bytes.extend_from_slice(&4u32.to_le_bytes());
    bytes.extend_from_slice(&4u32.to_le_bytes());
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&1u32.to_le_bytes());
    bytes.extend_from_slice(&[0u8; 44]);
    bytes.extend_from_slice(&32u32.to_le_bytes());
    bytes.extend_from_slice(&0x41u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&32u32.to_le_bytes());
    bytes.extend_from_slice(&0x00FF_0000u32.to_le_bytes());
    bytes.extend_from_slice(&0x0000_FF00u32.to_le_bytes());
    bytes.extend_from_slice(&0x0000_00FFu32.to_le_bytes());
    bytes.extend_from_slice(&0xFF00_0000u32.to_le_bytes());
    bytes.extend_from_slice(&0x1000u32.to_le_bytes());
    bytes.extend_from_slice(&[0u8; 16]);
    for _ in 0..16 {
        bytes.extend_from_slice(&[0, 0, 255, 255]);
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_header_of_a_dxt1_texture() {
        let Some(DdsHeader::Info(info)) = parse_dds_header(&sample_dxt1()) else {
            panic!("expected a DDS header");
        };
        assert_eq!((info.width, info.height), (4, 4));
        assert_eq!((info.depth, info.mipmaps, info.array_layers), (1, 1, 1));
        assert!(!info.cubemap);
        assert_eq!(info.format, "BC1 (DXT1)");
    }

    #[test]
    fn decodes_the_base_mip_to_bgra() {
        let decoded = decode_dds(&sample_dxt1(), 0).unwrap();
        assert_eq!((decoded.width, decoded.height), (4, 4));
        assert_eq!(decoded.pixels.len(), 4 * 4 * 4);
        // BC1 red decodes to RGBA (255, 0, 0), then swaps to BGRA for GPUI.
        assert_eq!(&decoded.pixels[..4], &[0, 0, 255, 255]);
    }

    #[test]
    fn short_and_foreign_headers_stay_honest() {
        assert_eq!(parse_dds_header(b"DDS "), Some(DdsHeader::Incomplete));
        assert_eq!(parse_dds_header(b"RSC7"), None);
    }

    #[test]
    fn parses_an_uncompressed_dds_for_import() {
        let dds = parse_dds_texture(&sample_uncompressed()).unwrap();
        assert_eq!((dds.width, dds.height, dds.levels), (4, 4, 1));
        assert_eq!(dds.format, DdsTextureFormat::A8R8G8B8);
        assert_eq!(dds.data.len(), 4 * 4 * 4);
        assert_eq!(dds.stride(), 16);
    }

    #[test]
    fn parses_a_dxt1_dds_for_import() {
        let dds = parse_dds_texture(&sample_dxt1()).unwrap();
        assert_eq!((dds.width, dds.height, dds.levels), (4, 4, 1));
        assert_eq!(dds.format, DdsTextureFormat::Dxt1);
        assert_eq!(dds.data.len(), 8);
        assert_eq!(dds.stride(), 2);
        let mut cubemap = sample_dxt1();
        cubemap[112..116].copy_from_slice(&0x200u32.to_le_bytes());
        assert!(parse_dds_texture(&cubemap).is_err());
        assert!(parse_dds_texture(&sample_dxt1()[..136]).is_ok());
        assert!(parse_dds_texture(b"not a dds").is_err());
        let mut truncated = sample_dxt1();
        truncated.pop();
        assert!(parse_dds_texture(&truncated).is_err());
    }

    #[test]
    fn exactly_128_header_bytes_are_complete() {
        let texture = sample_dxt1();
        assert!(matches!(
            parse_dds_header(&texture[..128]),
            Some(DdsHeader::Info(_))
        ));
    }

    #[test]
    fn reads_dx10_block_compressed_headers() {
        fn dx10(dxgi: u32, dimension: u32) -> Vec<u8> {
            let mut bytes = sample_dxt1();
            let payload = bytes.split_off(128);
            bytes[84..88].copy_from_slice(&0x3031_5844u32.to_le_bytes());
            bytes.extend_from_slice(&dxgi.to_le_bytes());
            bytes.extend_from_slice(&dimension.to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&1u32.to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&payload);
            bytes
        }
        let dds = parse_dds_texture(&dx10(71, 3)).unwrap();
        assert_eq!(dds.format, DdsTextureFormat::Dxt1);
        assert_eq!(dds.data.len(), 8);
        assert!(parse_dds_texture(&dx10(71, 4)).is_err());
        assert!(parse_dds_texture(&dx10(10, 3)).is_err());
    }

    #[test]
    fn the_preview_limit_is_exclusive_above_128_mib() {
        assert!(!exceeds_preview_limit(MAX_TEXTURE_BYTES));
        assert!(exceeds_preview_limit(MAX_TEXTURE_BYTES + 1));
    }

    #[test]
    fn a_file_under_the_limit_reaches_the_decoder() {
        let temp = tempfile::tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let mut bytes = sample_dxt1();
        bytes.resize(2 * 1024 * 1024, 0);
        std::fs::write(project.root.join("big.dds"), &bytes).unwrap();
        assert!(!matches!(
            decode_file(&project, Path::new("big.dds")),
            Err(PreviewFailure::TooLarge)
        ));
    }

    #[test]
    fn rejects_textures_that_would_decode_to_too_many_pixels() {
        let mut bytes = sample_dxt1();
        bytes[12..16].copy_from_slice(&32768u32.to_le_bytes());
        bytes[16..20].copy_from_slice(&32768u32.to_le_bytes());
        assert!(matches!(
            decode_dds(&bytes, 0),
            Err(reason) if reason.contains("too large")
        ));
    }
}
