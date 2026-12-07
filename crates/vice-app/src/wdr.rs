//! GTA IV drawables (`.wdr`). A WDR is an RSC5 resource whose system section
//! holds the drawable, shader group, models, and geometries; the graphics
//! section holds vertex and index buffers. This module reads metadata and the
//! highest-detail LOD's triangle mesh for the model preview.

use flate2::read::{DeflateDecoder, ZlibDecoder};
use std::fmt;
use std::io::Read;

/// The drawable resource type in the RSC5 header.
const DRAWABLE_TYPE: u32 = 0x6E;
const CODEC_DEFLATE: u16 = 0xDA78;
const CODEC_LZX: u16 = 0xF505;
/// System-segment and graphics-segment pointers use these top nibbles.
const SYSTEM_POINTER: u32 = 5;
const GRAPHICS_POINTER: u32 = 6;

/// A WDR is read completely into memory.
pub const MAX_WDR_BYTES: u64 = 256 * 1024 * 1024;
const MAX_SYSTEM: u64 = 64 * 1024 * 1024;
const MAX_GRAPHICS: u64 = 512 * 1024 * 1024;
const MAX_ITEMS: usize = 4_096;
const MAX_GEOMETRIES: usize = 65_536;
const MAX_PARAMS: usize = 1_024;
const MAX_STRING: usize = 260;
/// D3D9 primitive types: 0 point list through 5 triangle fan.
const MAX_PRIMITIVE: u16 = 5;
/// Caps on one decoded mesh. Map drawables are far below these; the limits
/// stop a corrupt list count from reserving unbounded memory.
pub const MAX_MESH_VERTICES: usize = 2_000_000;
pub const MAX_MESH_TRIANGLES: usize = 4_000_000;

/// The highest-detail triangle mesh of a drawable.
#[derive(Clone, Debug, PartialEq)]
pub struct WdrMesh {
    pub positions: Vec<[f32; 3]>,
    pub triangles: Vec<[u32; 3]>,
    pub bounds_min: [f32; 3],
    pub bounds_max: [f32; 3],
}

impl WdrMesh {
    pub fn is_empty(&self) -> bool {
        self.triangles.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct WdrMetadata {
    pub sphere: [f32; 4],
    pub bounds_min: [f32; 4],
    pub bounds_max: [f32; 4],
    /// Non-null LOD slots.
    pub lods: usize,
    pub models: usize,
    pub shaders: Vec<WdrShader>,
    /// Unique texture parameter names referenced by the shaders.
    pub textures: Vec<String>,
    pub geometries: usize,
    pub vertices: u64,
    pub indices: u64,
    pub faces: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WdrShader {
    pub name: String,
    pub effect: String,
}

/// One drawable inside a WDD, named by its hash.
#[derive(Clone, Debug, PartialEq)]
pub struct WddEntry {
    pub hash: u32,
    pub drawable: WdrMetadata,
}

/// Metadata read from a `.wdd` drawable dictionary.
#[derive(Clone, Debug, PartialEq)]
pub struct WddMetadata {
    pub entries: Vec<WddEntry>,
}

/// A drawable dictionary entry names its drawable by hash; without an external
/// GTA IV name table VICE shows the hash.
pub fn parse_dictionary(bytes: &[u8]) -> Result<WddMetadata, WdrError> {
    let (system, graphics) = resource_sections(bytes)?;
    Reader {
        system: &system,
        graphics: &graphics,
    }
    .read_dictionary()
}

/// Reads a WDR from a standalone `.wdr` file.
pub fn parse(bytes: &[u8]) -> Result<WdrMetadata, WdrError> {
    let (system, graphics) = resource_sections(bytes)?;
    Reader {
        system: &system,
        graphics: &graphics,
    }
    .read_drawable(0)
}

/// Decodes the highest-detail LOD's triangle list, strip, or fan geometry.
/// Metal and skinned geometry is already in model space, so no skeleton
/// transform is applied; the preview shows the bind pose.
pub fn parse_mesh(bytes: &[u8]) -> Result<WdrMesh, WdrError> {
    let (system, graphics) = resource_sections(bytes)?;
    Reader {
        system: &system,
        graphics: &graphics,
    }
    .read_mesh()
}

/// Validates the RSC5 container and returns the inflated system and graphics
/// sections. Both drawables and drawable dictionaries use the drawable type.
fn resource_sections(bytes: &[u8]) -> Result<(Vec<u8>, Vec<u8>), WdrError> {
    if bytes.len() < 14 {
        return Err(WdrError::Incomplete);
    }
    if u32::from_le_bytes(bytes[0..4].try_into().unwrap()) != 0x0543_5352 {
        return Err(WdrError::NotDrawable);
    }
    let resource_type = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
    if resource_type != DRAWABLE_TYPE {
        return Err(WdrError::NotDrawable);
    }
    let codec = u16::from_le_bytes(bytes[12..14].try_into().unwrap());
    match codec {
        CODEC_DEFLATE => {}
        CODEC_LZX => return Err(WdrError::Lzx),
        _ => return Err(WdrError::UnsupportedCodec),
    }
    let flags = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
    let (system_size, graphics_size) = vice_core::rsc5_section_sizes(flags);
    if system_size > MAX_SYSTEM
        || graphics_size > MAX_GRAPHICS
        || system_size
            .checked_add(graphics_size)
            .is_none_or(|total| total > MAX_SYSTEM + MAX_GRAPHICS)
    {
        return Err(WdrError::TooLarge);
    }
    let expected = system_size + graphics_size;
    let decompressed = inflate(&bytes[14..], expected as usize)?;
    let system = decompressed
        .get(..system_size as usize)
        .ok_or(WdrError::Malformed(
            "the decompressed data is shorter than the system section",
        ))?
        .to_vec();
    let graphics = decompressed
        .get(system_size as usize..system_size as usize + graphics_size as usize)
        .ok_or(WdrError::Malformed(
            "the decompressed data is shorter than the graphics section",
        ))?
        .to_vec();
    Ok((system, graphics))
}

#[derive(Debug, PartialEq, Eq)]
pub enum WdrError {
    NotDrawable,
    Incomplete,
    Lzx,
    UnsupportedCodec,
    TooLarge,
    Deflate,
    Malformed(&'static str),
}

impl fmt::Display for WdrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotDrawable => f.write_str("the file is not a drawable"),
            Self::Incomplete => f.write_str("the drawable is incomplete"),
            Self::Lzx => f.write_str("this drawable uses LZX compression"),
            Self::UnsupportedCodec => {
                f.write_str("this drawable uses an unsupported compression codec")
            }
            Self::TooLarge => f.write_str("the drawable is too large"),
            Self::Deflate => f.write_str("the drawable could not be decompressed"),
            Self::Malformed(reason) => f.write_str(reason),
        }
    }
}

fn inflate(bytes: &[u8], expected: usize) -> Result<Vec<u8>, WdrError> {
    let raw = inflate_with(DeflateDecoder::new(bytes), expected);
    if raw.as_ref().is_ok_and(|data| data.len() >= expected) {
        return raw;
    }
    let zlib = inflate_with(ZlibDecoder::new(bytes), expected);
    if zlib.as_ref().is_ok_and(|data| data.len() >= expected) {
        return zlib;
    }
    Err(WdrError::Deflate)
}

fn inflate_with(decoder: impl Read, expected: usize) -> Result<Vec<u8>, WdrError> {
    let mut data = Vec::new();
    decoder
        .take(expected.saturating_add(1) as u64)
        .read_to_end(&mut data)
        .map_err(|_| WdrError::Deflate)?;
    Ok(data)
}

struct Reader<'a> {
    system: &'a [u8],
    graphics: &'a [u8],
}

/// One element format in the 16-slot GTA IV vertex declaration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VertexFormat {
    F16(u8),
    F32(u8),
    UByte4,
    Color,
    Dec3N,
}

impl VertexFormat {
    fn from_nibble(nibble: u8) -> Option<Self> {
        match nibble {
            0..=3 => Some(Self::F16(nibble + 1)),
            4..=7 => Some(Self::F32(nibble - 3)),
            8 => Some(Self::UByte4),
            9 => Some(Self::Color),
            10 => Some(Self::Dec3N),
            _ => None,
        }
    }

    fn bytes(self) -> usize {
        match self {
            Self::F16(components) => usize::from(components) * 2,
            Self::F32(components) => usize::from(components) * 4,
            Self::UByte4 | Self::Color | Self::Dec3N => 4,
        }
    }

    /// Decodes the first three components at `at`. Formats with fewer than
    /// three components get a zero for the missing axes.
    fn point(self, data: &[u8], at: usize) -> Result<[f32; 3], WdrError> {
        let mut point = [0.0; 3];
        match self {
            Self::F16(components) => {
                for (axis, value) in point.iter_mut().enumerate().take(usize::from(components)) {
                    let bits = read_u16(data, at + axis * 2)?;
                    *value = half_to_f32(bits);
                }
            }
            Self::F32(components) => {
                for (axis, value) in point.iter_mut().enumerate().take(usize::from(components)) {
                    *value = f32::from_bits(read_u32(data, at + axis * 4)?);
                }
            }
            Self::UByte4 => {
                for (axis, value) in point.iter_mut().enumerate() {
                    *value = f32::from(data[at + axis]) / 255.0;
                }
            }
            Self::Color => {
                // Stored BGRA; position decoding rarely sees this slot.
                point = [
                    f32::from(data[at + 2]) / 255.0,
                    f32::from(data[at + 1]) / 255.0,
                    f32::from(data[at]) / 255.0,
                ];
            }
            Self::Dec3N => {
                let packed = read_u32(data, at)?;
                for (axis, value) in point.iter_mut().enumerate() {
                    let field = (packed >> (axis * 10)) & 0x3FF;
                    let signed = ((field << 22) as i32) >> 22;
                    *value = signed as f32 / 511.0;
                }
            }
        }
        Ok(point)
    }
}

fn read_u16(data: &[u8], at: usize) -> Result<u16, WdrError> {
    data.get(at..at + 2)
        .map(|bytes| u16::from_le_bytes(bytes.try_into().unwrap()))
        .ok_or(WdrError::Malformed("a mesh buffer is out of bounds"))
}

fn read_u32(data: &[u8], at: usize) -> Result<u32, WdrError> {
    data.get(at..at + 4)
        .map(|bytes| u32::from_le_bytes(bytes.try_into().unwrap()))
        .ok_or(WdrError::Malformed("a mesh buffer is out of bounds"))
}

fn half_to_f32(bits: u16) -> f32 {
    let sign = if bits & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exponent = (bits >> 10) & 0x1F;
    let fraction = f32::from(bits & 0x03FF);
    match exponent {
        0 => sign * (fraction / 1024.0) * 2.0f32.powi(-14),
        0x1F if fraction == 0.0 => sign * f32::INFINITY,
        0x1F => f32::NAN,
        _ => sign * (1.0 + fraction / 1024.0) * 2.0f32.powi(i32::from(exponent) - 15),
    }
}

impl Reader<'_> {
    fn u8(&self, at: usize) -> Result<u8, WdrError> {
        self.system
            .get(at)
            .copied()
            .ok_or(WdrError::Malformed("a drawable field is out of bounds"))
    }

    fn u16(&self, at: usize) -> Result<u16, WdrError> {
        self.system
            .get(at..at + 2)
            .map(|bytes| u16::from_le_bytes(bytes.try_into().unwrap()))
            .ok_or(WdrError::Malformed("a drawable field is out of bounds"))
    }

    fn u32(&self, at: usize) -> Result<u32, WdrError> {
        self.system
            .get(at..at + 4)
            .map(|bytes| u32::from_le_bytes(bytes.try_into().unwrap()))
            .ok_or(WdrError::Malformed("a drawable field is out of bounds"))
    }

    fn f32(&self, at: usize) -> Result<f32, WdrError> {
        self.u32(at).map(f32::from_bits)
    }

    fn vec4(&self, at: usize) -> Result<[f32; 4], WdrError> {
        Ok([
            self.f32(at)?,
            self.f32(at + 4)?,
            self.f32(at + 8)?,
            self.f32(at + 12)?,
        ])
    }

    /// Resolves a tagged system pointer. Zero is null; other segments and
    /// out-of-range offsets are rejected.
    fn system_pointer(&self, at: usize) -> Result<Option<usize>, WdrError> {
        let word = self.u32(at)?;
        if word == 0 {
            return Ok(None);
        }
        if word >> 28 != SYSTEM_POINTER {
            return Err(WdrError::Malformed("a system pointer is invalid"));
        }
        let offset = (word & 0x0FFF_FFFF) as usize;
        if offset >= self.system.len() {
            return Err(WdrError::Malformed("a system pointer is out of bounds"));
        }
        Ok(Some(offset))
    }

    /// Reads a pointer collection: a pointer word, a u16 count, a u16 size
    /// word, then one system pointer per item.
    fn pointer_list(&self, at: usize) -> Result<Vec<usize>, WdrError> {
        let list = self
            .system_pointer(at)?
            .ok_or(WdrError::Malformed("a pointer list is missing"))?;
        let count = usize::from(self.u16(at + 4)?);
        let _size = self.u16(at + 6)?;
        if count > MAX_ITEMS {
            return Err(WdrError::Malformed("a pointer list is too large"));
        }
        let mut items = Vec::with_capacity(count);
        for index in 0..count {
            let item = self
                .system_pointer(list + index * 4)?
                .ok_or(WdrError::Malformed("a pointer list contains a null entry"))?;
            items.push(item);
        }
        Ok(items)
    }

    fn string(&self, at: usize) -> Result<String, WdrError> {
        let tail = self
            .system
            .get(at..)
            .ok_or(WdrError::Malformed("a string pointer is out of bounds"))?;
        let length = tail
            .iter()
            .take(MAX_STRING)
            .position(|byte| *byte == 0)
            .ok_or(WdrError::Malformed("a string is not terminated"))?;
        let bytes = &tail[..length];
        if bytes.iter().any(|byte| *byte < 0x20 && *byte != b'\t') {
            return Err(WdrError::Malformed("a string contains control bytes"));
        }
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }

    fn read_drawable(&self, at: usize) -> Result<WdrMetadata, WdrError> {
        let mut metadata = WdrMetadata {
            sphere: self.vec4(at + 16)?,
            bounds_min: self.vec4(at + 32)?,
            bounds_max: self.vec4(at + 48)?,
            lods: 0,
            models: 0,
            shaders: Vec::new(),
            textures: Vec::new(),
            geometries: 0,
            vertices: 0,
            indices: 0,
            faces: 0,
        };
        if let Some(group) = self.system_pointer(at + 8)? {
            self.read_shader_group(group, &mut metadata)?;
        }
        for slot in 0..4 {
            let Some(lod) = self.system_pointer(at + 64 + slot * 4)? else {
                continue;
            };
            metadata.lods += 1;
            for model in self.pointer_list(lod)? {
                self.read_model(model, &mut metadata)?;
            }
        }
        Ok(metadata)
    }

    fn read_dictionary(&self) -> Result<WddMetadata, WdrError> {
        let hash_count = usize::from(self.u16(20)?);
        if hash_count > MAX_ITEMS {
            return Err(WdrError::Malformed("the dictionary has too many entries"));
        }
        let hashes = self.system_pointer(16)?;
        let drawables = self.pointer_list(24)?;
        let mut entries = Vec::with_capacity(drawables.len());
        for (index, drawable) in drawables.into_iter().enumerate() {
            let hash = match hashes {
                Some(list) if index < hash_count => self.u32(list + index * 4)?,
                _ => 0,
            };
            entries.push(WddEntry {
                hash,
                drawable: self.read_drawable(drawable)?,
            });
        }
        Ok(WddMetadata { entries })
    }

    fn read_shader_group(&self, at: usize, metadata: &mut WdrMetadata) -> Result<(), WdrError> {
        for shader in self.pointer_list(at + 8)? {
            let name = match self.system_pointer(shader + 68)? {
                Some(offset) => self.string(offset)?,
                None => String::new(),
            };
            let effect = match self.system_pointer(shader + 72)? {
                Some(offset) => self.string(offset)?,
                None => String::new(),
            };
            let parameters = self.u32(shader + 28)? as usize;
            if parameters > MAX_PARAMS {
                return Err(WdrError::Malformed("a shader has too many parameters"));
            }
            let offsets = self.system_pointer(shader + 20)?;
            let types = self.system_pointer(shader + 36)?;
            if let (Some(offsets), Some(types)) = (offsets, types) {
                for index in 0..parameters {
                    if self.u8(types + index)? != 0 {
                        continue;
                    }
                    let Some(payload) = self.system_pointer(offsets + index * 4)? else {
                        continue;
                    };
                    let Some(name_pointer) = self.system_pointer(payload + 20)? else {
                        continue;
                    };
                    let texture = self.string(name_pointer)?;
                    if !texture.is_empty()
                        && !metadata
                            .textures
                            .iter()
                            .any(|known| known.eq_ignore_ascii_case(&texture))
                    {
                        metadata.textures.push(texture);
                    }
                }
            }
            metadata.shaders.push(WdrShader { name, effect });
        }
        Ok(())
    }

    fn read_model(&self, at: usize, metadata: &mut WdrMetadata) -> Result<(), WdrError> {
        metadata.models += 1;
        let geometries = self.pointer_list(at + 4)?;
        for geometry in geometries {
            if metadata.geometries >= MAX_GEOMETRIES {
                return Err(WdrError::Malformed("the drawable has too many geometries"));
            }
            let indices = u64::from(self.u32(geometry + 44)?);
            let faces = u64::from(self.u32(geometry + 48)?);
            let vertices = u64::from(self.u16(geometry + 52)?);
            let primitive = self.u16(geometry + 54)?;
            if primitive > MAX_PRIMITIVE {
                return Err(WdrError::Malformed("the geometry primitive is invalid"));
            }
            metadata.geometries += 1;
            metadata.indices = metadata.indices.saturating_add(indices);
            metadata.faces = metadata.faces.saturating_add(faces);
            metadata.vertices = metadata.vertices.saturating_add(vertices);
        }
        Ok(())
    }

    fn u64(&self, at: usize) -> Result<u64, WdrError> {
        self.system
            .get(at..at + 8)
            .map(|bytes| u64::from_le_bytes(bytes.try_into().unwrap()))
            .ok_or(WdrError::Malformed("a drawable field is out of bounds"))
    }

    /// Resolves a tagged graphics pointer. Graphics offsets are relative to
    /// the start of the graphics section.
    fn graphics_pointer_word(&self, word: u32) -> Result<Option<usize>, WdrError> {
        if word == 0 {
            return Ok(None);
        }
        if word >> 28 != GRAPHICS_POINTER {
            return Err(WdrError::Malformed("a graphics pointer is invalid"));
        }
        let offset = (word & 0x0FFF_FFFF) as usize;
        if offset >= self.graphics.len() {
            return Err(WdrError::Malformed("a graphics pointer is out of bounds"));
        }
        Ok(Some(offset))
    }

    fn read_declaration(&self, at: usize) -> Result<Option<VertexDeclaration>, WdrError> {
        let usage = self.u32(at)?;
        let declared_stride = usize::from(self.u16(at + 4)?);
        let types = self.u64(at + 8)?;
        if usage & 1 == 0 {
            return Ok(None);
        }
        let position_type = VertexFormat::from_nibble((types & 0xF) as u8)
            .ok_or(WdrError::Malformed("the vertex position format is unknown"))?;
        let mut used = 0usize;
        for slot in 0..16 {
            if usage & (1 << slot) == 0 {
                continue;
            }
            let nibble = ((types >> (slot * 4)) & 0xF) as u8;
            let format = VertexFormat::from_nibble(nibble)
                .ok_or(WdrError::Malformed("a vertex element format is unknown"))?;
            used = used
                .checked_add(format.bytes())
                .ok_or(WdrError::Malformed("the vertex stride is too large"))?;
        }
        let stride = if declared_stride == 0 {
            used
        } else {
            declared_stride
        };
        if stride < used || stride > MAX_SYSTEM as usize {
            return Err(WdrError::Malformed("the vertex stride is invalid"));
        }
        Ok(Some(VertexDeclaration {
            stride,
            position_type,
        }))
    }

    fn read_mesh(&self) -> Result<WdrMesh, WdrError> {
        // LOD 0 is the highest detail. If it holds no triangles, fall through
        // to the next non-null LOD so the preview still has something to show.
        for slot in 0..4 {
            let Some(lod) = self.system_pointer(64 + slot * 4)? else {
                continue;
            };
            let mut mesh = WdrMesh {
                positions: Vec::new(),
                triangles: Vec::new(),
                bounds_min: [0.0; 3],
                bounds_max: [0.0; 3],
            };
            for model in self.pointer_list(lod)? {
                for geometry in self.pointer_list(model + 4)? {
                    self.read_geometry_mesh(geometry, &mut mesh)?;
                }
            }
            if !mesh.triangles.is_empty() {
                mesh.compute_bounds();
                return Ok(mesh);
            }
        }
        Ok(WdrMesh {
            positions: Vec::new(),
            triangles: Vec::new(),
            bounds_min: [0.0; 3],
            bounds_max: [0.0; 3],
        })
    }

    fn read_geometry_mesh(&self, at: usize, mesh: &mut WdrMesh) -> Result<(), WdrError> {
        let primitive = self.u16(at + 54)?;
        if !(3..=5).contains(&primitive) {
            return Ok(());
        }
        let Some(vertex_buffer) = self.system_pointer(at + 12)? else {
            return Ok(());
        };
        let Some(index_buffer) = self.system_pointer(at + 28)? else {
            return Ok(());
        };
        let Some(declaration_at) = self.system_pointer(vertex_buffer + 16)? else {
            return Err(WdrError::Malformed("a geometry has no vertex declaration"));
        };
        let Some(declaration) = self.read_declaration(declaration_at)? else {
            return Ok(());
        };
        let vertex_buffer_count = usize::from(self.u16(vertex_buffer + 4)?);
        let geometry_vertices = usize::from(self.u16(at + 52)?);
        let vertex_count = if vertex_buffer_count == 0 {
            geometry_vertices
        } else {
            vertex_buffer_count
        };
        if vertex_count == 0 {
            return Ok(());
        }
        let Some(vertices_at) = self.graphics_pointer_word(self.u32(vertex_buffer + 8)?)? else {
            return Ok(());
        };
        let buffer_stride = usize::try_from(self.u32(vertex_buffer + 12)?)
            .map_err(|_| WdrError::Malformed("the vertex stride is too large"))?;
        let stride = if declaration.stride != 0 {
            declaration.stride
        } else {
            buffer_stride
        };
        if stride < declaration.position_type.bytes() {
            return Err(WdrError::Malformed("the vertex stride is too small"));
        }
        if mesh.positions.len().saturating_add(vertex_count) > MAX_MESH_VERTICES {
            return Err(WdrError::Malformed("the drawable has too many vertices"));
        }
        let vertex_bytes = stride
            .checked_mul(vertex_count)
            .ok_or(WdrError::Malformed("the vertex buffer is too large"))?;
        let vertex_data = self
            .graphics
            .get(vertices_at..vertices_at.saturating_add(vertex_bytes))
            .ok_or(WdrError::Malformed("the vertex buffer is out of bounds"))?;
        let first_vertex = u32::try_from(mesh.positions.len())
            .map_err(|_| WdrError::Malformed("the drawable has too many vertices"))?;

        for vertex in 0..vertex_count {
            let position = declaration
                .position_type
                .point(vertex_data, vertex * stride)?;
            mesh.positions.push(position);
        }

        let index_buffer_count = self.u32(index_buffer + 4)? as usize;
        let geometry_indices = self.u32(at + 44)? as usize;
        let index_count = if index_buffer_count == 0 {
            geometry_indices
        } else {
            index_buffer_count
        };
        let Some(indices_at) = self.graphics_pointer_word(self.u32(index_buffer + 8)?)? else {
            mesh.positions.truncate(first_vertex as usize);
            return Ok(());
        };
        let index_bytes = index_count
            .checked_mul(2)
            .ok_or(WdrError::Malformed("the index buffer is too large"))?;
        let index_data = self
            .graphics
            .get(indices_at..indices_at.saturating_add(index_bytes))
            .ok_or(WdrError::Malformed("the index buffer is out of bounds"))?;
        let index = |position: usize| -> Result<u32, WdrError> {
            let value = usize::from(read_u16(index_data, position * 2)?);
            if value >= vertex_count {
                return Err(WdrError::Malformed(
                    "a geometry index references a missing vertex",
                ));
            }
            Ok(first_vertex + value as u32)
        };
        let push = |mesh: &mut WdrMesh, a: u32, b: u32, c: u32| -> Result<(), WdrError> {
            if a == b || b == c || a == c {
                return Ok(());
            }
            if mesh.triangles.len() >= MAX_MESH_TRIANGLES {
                return Err(WdrError::Malformed("the drawable has too many triangles"));
            }
            mesh.triangles.push([a, b, c]);
            Ok(())
        };
        match primitive {
            3 => {
                for triangle in 0..index_count / 3 {
                    let a = index(triangle * 3)?;
                    let b = index(triangle * 3 + 1)?;
                    let c = index(triangle * 3 + 2)?;
                    push(mesh, a, b, c)?;
                }
            }
            4 => {
                for triangle in 0..index_count.saturating_sub(2) {
                    let a = index(triangle)?;
                    let b = index(triangle + 1)?;
                    let c = index(triangle + 2)?;
                    if triangle % 2 == 0 {
                        push(mesh, a, b, c)?;
                    } else {
                        push(mesh, b, a, c)?;
                    }
                }
            }
            5 => {
                let center = index(0)?;
                for triangle in 1..index_count.saturating_sub(1) {
                    let b = index(triangle)?;
                    let c = index(triangle + 1)?;
                    push(mesh, center, b, c)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

struct VertexDeclaration {
    stride: usize,
    position_type: VertexFormat,
}

impl WdrMesh {
    fn compute_bounds(&mut self) {
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        let mut any = false;
        for position in &self.positions {
            if !position.iter().all(|value| value.is_finite()) {
                continue;
            }
            any = true;
            for axis in 0..3 {
                min[axis] = min[axis].min(position[axis]);
                max[axis] = max[axis].max(position[axis]);
            }
        }
        if any {
            self.bounds_min = min;
            self.bounds_max = max;
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn put_u16(data: &mut [u8], offset: usize, value: u16) {
        data[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
    }

    fn put_u32(data: &mut [u8], offset: usize, value: u32) {
        data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn put_f32(data: &mut [u8], offset: usize, value: f32) {
        put_u32(data, offset, value.to_bits());
    }

    fn sys(offset: u32) -> u32 {
        (SYSTEM_POINTER << 28) | offset
    }

    /// Writes one complete drawable at `base` in the system section, with a
    /// four-vertex triangle list in the graphics section.
    fn write_drawable(system: &mut [u8], graphics: &mut [u8], base: usize) {
        let at = |offset: usize| base + offset;
        let pointer = |offset: usize| sys(at(offset) as u32);

        // Drawable header.
        put_u32(system, at(8), pointer(0x100));
        for (index, value) in [1.0, 2.0, 3.0, 4.0].into_iter().enumerate() {
            put_f32(system, at(16 + index * 4), value);
        }
        for (index, value) in [-1.0, -2.0, -3.0, 0.0].into_iter().enumerate() {
            put_f32(system, at(32 + index * 4), value);
        }
        for (index, value) in [1.0, 2.0, 3.0, 0.0].into_iter().enumerate() {
            put_f32(system, at(48 + index * 4), value);
        }
        put_u32(system, at(64), pointer(0x300));
        for (index, value) in [9999.0; 4].into_iter().enumerate() {
            put_f32(system, at(80 + index * 4), value);
        }

        // Shader group and its one shader.
        put_u32(system, at(0x100 + 8), pointer(0x180));
        put_u16(system, at(0x100 + 12), 1);
        put_u32(system, at(0x180), pointer(0x200));
        put_u32(system, at(0x200 + 20), pointer(0x240));
        put_u32(system, at(0x200 + 28), 1);
        put_u32(system, at(0x200 + 36), pointer(0x250));
        put_u32(system, at(0x200 + 52), pointer(0x260));
        put_u32(system, at(0x200 + 68), pointer(0x280));
        put_u32(system, at(0x200 + 72), pointer(0x290));
        put_u32(system, at(0x240), pointer(0x2A0));
        system[at(0x250)] = 0;
        put_u32(system, at(0x260), 0);
        put_u32(system, at(0x2A0 + 20), pointer(0x2C0));
        system[at(0x280)..at(0x28A)].copy_from_slice(b"gta_normal");
        system[at(0x290)..at(0x29A)].copy_from_slice(b"normal.fxc");
        system[at(0x2C0)..at(0x2C5)].copy_from_slice(b"wall\0");

        // LOD group, model, geometry list, bounds, and shader map.
        put_u32(system, at(0x300), pointer(0x320));
        put_u16(system, at(0x304), 1);
        put_u32(system, at(0x320), pointer(0x340));
        put_u32(system, at(0x340 + 4), pointer(0x380));
        put_u16(system, at(0x348), 1);
        put_u32(system, at(0x340 + 12), pointer(0x3A0));
        put_u32(system, at(0x340 + 16), pointer(0x3C0));
        put_u16(system, at(0x340 + 26), 1);
        put_u32(system, at(0x380), pointer(0x3E0));
        put_u16(system, at(0x3C0), 0);

        // Geometry and its buffer headers.
        put_u32(system, at(0x3E0 + 12), pointer(0x440));
        put_u32(system, at(0x3E0 + 28), pointer(0x480));
        put_u32(system, at(0x3E0 + 44), 6);
        put_u32(system, at(0x3E0 + 48), 2);
        put_u16(system, at(0x3E0 + 52), 4);
        put_u16(system, at(0x3E0 + 54), 3);
        put_u16(system, at(0x3E0 + 60), 12);
        put_u16(system, at(0x440 + 4), 4);
        put_u32(system, at(0x440 + 8), 0x6000_0000);
        put_u32(system, at(0x440 + 12), 12);
        put_u32(system, at(0x440 + 16), pointer(0x500));
        put_u32(system, at(0x480 + 4), 6);
        put_u32(system, at(0x480 + 8), 0x6000_0080);

        // One position-only declaration: F32x3, stride 12.
        put_u32(system, at(0x500), 1);
        put_u16(system, at(0x500 + 4), 12);
        put_u32(system, at(0x500 + 8), 6);

        for (vertex, position) in [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
            [0.0, 1.0, 0.0],
        ]
        .into_iter()
        .enumerate()
        {
            for (axis, value) in position.into_iter().enumerate() {
                put_f32(graphics, vertex * 12 + axis * 4, value);
            }
        }
        for (index, value) in [0u16, 1, 2, 0, 2, 3].into_iter().enumerate() {
            put_u16(graphics, 0x80 + index * 2, value);
        }
    }

    fn container(system: &[u8], graphics: &[u8]) -> Vec<u8> {
        // System 0x800 and graphics 0x200: mantissa 8 and 2 with exponent 0.
        let flags = 8u32 | (2 << 15);
        let mut encoder =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut encoder, system).unwrap();
        std::io::Write::write_all(&mut encoder, graphics).unwrap();
        let compressed = encoder.finish().unwrap();
        let mut file = Vec::new();
        file.extend_from_slice(b"RSC\x05");
        file.extend_from_slice(&DRAWABLE_TYPE.to_le_bytes());
        file.extend_from_slice(&flags.to_le_bytes());
        file.extend_from_slice(&CODEC_DEFLATE.to_le_bytes());
        file.extend_from_slice(&compressed);
        file
    }

    /// A hand-built drawable with one LOD, one model, one shader, one texture,
    /// and one triangle-list geometry. It validates the parser against the
    /// documented GTA IV layout; it is not a game asset.
    pub(crate) fn sample_wdr() -> Vec<u8> {
        let mut system = vec![0u8; 0x800];
        let mut graphics = vec![0u8; 0x200];
        write_drawable(&mut system, &mut graphics, 0);
        container(&system, &graphics)
    }

    /// A hand-built dictionary with one drawable named by its Joaat hash.
    pub(crate) fn sample_wdd() -> Vec<u8> {
        let mut system = vec![0u8; 0x800];
        let mut graphics = vec![0u8; 0x200];
        let hash = crate::rpf::joaat("first");
        put_u32(&mut system, 16, sys(0x40));
        put_u16(&mut system, 20, 1);
        put_u32(&mut system, 24, sys(0x60));
        put_u16(&mut system, 28, 1);
        put_u32(&mut system, 0x40, hash);
        put_u32(&mut system, 0x60, sys(0x80));
        write_drawable(&mut system, &mut graphics, 0x80);
        container(&system, &graphics)
    }

    #[test]
    fn parses_a_synthetic_drawable() {
        let metadata = parse(&sample_wdr()).unwrap();
        assert_eq!(metadata.lods, 1);
        assert_eq!(metadata.models, 1);
        assert_eq!(metadata.shaders.len(), 1);
        assert_eq!(metadata.shaders[0].name, "gta_normal");
        assert_eq!(metadata.shaders[0].effect, "normal.fxc");
        assert_eq!(metadata.textures, vec!["wall".to_owned()]);
        assert_eq!(metadata.geometries, 1);
        assert_eq!(
            (metadata.vertices, metadata.indices, metadata.faces),
            (4, 6, 2)
        );
        assert_eq!(metadata.sphere, [1.0, 2.0, 3.0, 4.0]);
        assert_eq!(metadata.bounds_min, [-1.0, -2.0, -3.0, 0.0]);
        assert_eq!(metadata.bounds_max, [1.0, 2.0, 3.0, 0.0]);
    }

    #[test]
    fn decodes_a_synthetic_mesh() {
        let mesh = parse_mesh(&sample_wdr()).unwrap();
        assert_eq!(mesh.positions.len(), 4);
        assert_eq!(
            mesh.positions,
            vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [1.0, 1.0, 0.0],
                [0.0, 1.0, 0.0],
            ]
        );
        assert_eq!(mesh.triangles, vec![[0, 1, 2], [0, 2, 3]]);
        assert_eq!(mesh.bounds_min, [0.0, 0.0, 0.0]);
        assert_eq!(mesh.bounds_max, [1.0, 1.0, 0.0]);
        assert!(!mesh.is_empty());
    }

    #[test]
    fn decodes_half_floats() {
        assert_eq!(half_to_f32(0x3C00), 1.0);
        assert_eq!(half_to_f32(0xC000), -2.0);
        assert_eq!(half_to_f32(0x0000), 0.0);
        assert!(half_to_f32(0x7C00).is_infinite());
    }

    #[test]
    fn parses_a_synthetic_drawable_dictionary() {
        let metadata = parse_dictionary(&sample_wdd()).unwrap();
        assert_eq!(metadata.entries.len(), 1);
        assert_eq!(metadata.entries[0].hash, crate::rpf::joaat("first"));
        assert_eq!(metadata.entries[0].drawable.lods, 1);
        assert_eq!(metadata.entries[0].drawable.shaders[0].name, "gta_normal");
        assert_eq!(
            metadata.entries[0].drawable.textures,
            vec!["wall".to_owned()]
        );
    }

    #[test]
    fn rejects_other_resources_and_bad_bodies() {
        assert!(matches!(
            parse(b"not a drawable"),
            Err(WdrError::NotDrawable)
        ));

        let mut wtd = sample_wdr();
        wtd[4..8].copy_from_slice(&8u32.to_le_bytes());
        assert!(matches!(parse(&wtd), Err(WdrError::NotDrawable)));

        let mut lzx = sample_wdr();
        lzx[12..14].copy_from_slice(&CODEC_LZX.to_le_bytes());
        assert_eq!(parse(&lzx), Err(WdrError::Lzx));

        let mut corrupt = sample_wdr();
        corrupt.truncate(20);
        assert!(parse(&corrupt).is_err());
    }
}
