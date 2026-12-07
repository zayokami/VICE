# GTA IV WDR (drawable) format notes

Researched 2026-12-06 for VICE's metadata reader and extended on 2026-12-07
with geometry decoding. Layouts come from the LibertyFlux GTA IV model reader
and are cross-checked against the RSC5 format notes used for WTD resources.
VICE validates the parser with a hand-built fixture, and all 180 `.wdr` files
in `pc/data/maps/east/bronx_w2.img` from a local GTA IV install decode to
non-empty, finite meshes.

## Container

- `.wdr` is an RSC5 resource, magic `RSC\x05` (`0x0543_5352`).
- Header: 14 bytes — magic, resource type `0x6E`, flags, codec.
  - Flags encode the inflated system and graphics sizes with 11-bit mantissas
    and 4-bit exponents: `mantissa << (exponent + 8)`.
  - Codec `0xDA78` is Deflate; `0xF505` is LZX (console only).
- The body is one compressed stream holding the system section first and the
  graphics section second.
- Internal pointers are 32-bit: zero is null, the top nibble selects a segment
  (`5` system, `6` graphics), and the low 28 bits are an offset.

## Drawable header (system offsets)

| Offset | Size | Field |
| ---: | ---: | --- |
| 0 | 4 | vtable |
| 4 | 4 | block map |
| 8 | 4 | shader-group pointer |
| 12 | 4 | skeleton pointer |
| 16 | 16 | bounding-sphere centre (four floats) |
| 32 | 16 | bounds minimum |
| 48 | 16 | bounds maximum |
| 64 | 16 | four LOD slot pointers |
| 80 | 16 | absolute maximum |

## Pointer collections

A collection is a system pointer at `+0`, a `u16` count at `+4`, a `u16` size
word at `+6`, then one system pointer per item at the target address. VICE caps
collections at 4,096 items.

## Shader group

- Shader list: a pointer collection at group `+8`.
- Each shader has:
  - parameter offsets pointer at `+20`, count at `+28`, types pointer at `+36`;
  - name pointer at `+68` and effect pointer at `+72`.
- Parameter type `0` is a texture: the parameter payload has a name pointer at
  `+20`.
- Parameter counts are capped at 1,024.

## Drawable dictionary (`.wdd`)

A drawable dictionary uses the same RSC5 drawable type and system/graphics
split. Its system section starts with:

| Offset | Size | Field |
| ---: | ---: | --- |
| 0 | 4 | vtable |
| 4 | 4 | block map |
| 8 | 4 | parent (zero) |
| 12 | 4 | usage count (one) |
| 16 | 4 | system pointer to the name-hash array |
| 20 | 2 | hash count |
| 22 | 2 | hash size word |
| 24 | — | drawable pointer collection |

Hash entry `i` names drawable entry `i`. VICE shows the hash because GTA IV
name hashes need an external name table. Each drawable is parsed with the same
reader as a standalone WDR and contributes to the dictionary totals.

## Models and geometries

- LOD slot 0 is the highest detail. The mesh reader uses the first non-null
  LOD that produces triangles; other LODs are not overlaid in the preview.
- Each LOD collection item is a model.
- Model `+4` is a geometry pointer collection.
- Geometry fields: vertex-buffer pointer `+12`, index-buffer pointer `+28`,
  index count `+44`, face count `+48`, vertex count `+52`, primitive `+54`
  (D3D9 point through triangle fan), stride `+60`, matrix-palette count `+62`.
- Vertex buffer: vertex count `u16` at `+4`, graphics pointer at `+8`, stride
  `u32` at `+12`, vertex-declaration system pointer at `+16`.
- Index buffer: index count `u32` at `+4`, graphics pointer at `+8`, then
  `u16` indices.
- Graphics pointers use top nibble `6`; their low 28 bits are an offset from
  the start of the graphics section. System pointers use nibble `5`.

### Vertex declaration

The 16-byte declaration stores a usage mask `u32` at `+0`, a `u16` stride at
`+4`, two bytes at `+6`/`+7`, and sixteen 4-bit type nibbles packed in a `u64`
at `+8`.

- Slots: 0 Position, 1 BlendWeight, 2 BlendIndices, 3 Normal, 4/5 Color,
  6–13 TexCoord0–7, 14 Tangent, 15 Binormal.
- Types: 0–3 `F16x1`–`F16x4`, 4–7 `F32x1`–`F32x4`, 8 `UByte4`, 9 `Color`
  (BGRA), 10 `Dec3N` (10-10-10-2 signed normalized).
- Elements are tightly packed in slot order, so Position starts at byte 0.
  The reader validates the declared stride against the summed element sizes.

### Triangles

Primitive 3 is a triangle list, 4 a triangle strip with alternating winding,
and 5 a triangle fan. Degenerate triangles are dropped, indices are checked
against the vertex count, and one mesh holds at most 2,000,000 vertices and
4,000,000 triangles.

## Model preview

**Preview Model** is available for a selected `.wdr` and from a `.wdr` entry
inside an archive. The highest-detail mesh is decoded in a background job and
rendered by VICE's own software rasterizer: orbit with a left drag, zoom with
the wheel, and reset with **R** or the toolbar button. A lower-left XYZ
orientation gizmo rotates with the camera and labels its red X, green Y, and
blue Z arrows. The viewport also draws the model-space world axes through the
origin and a ground grid at Z=0, with 1/2/5 decimal cell sizes adapted to the
model radius and zoom. Grid and axes are clipped to the viewport, depth-tested
against the mesh, and drawn without depth writes, so geometry occludes them
without z-fighting on coplanar faces. The viewport is
orthographic, centers and scales the mesh from its bounds, renders both faces
with flat directional shading, and uses 2× supersampling. Textures, normals,
skin weights, matrix palettes, skeleton poses, and per-model transforms are
not applied, so the preview shows the geometry's bind-pose model space.

## VICE scope

Implemented for `.wdr` and `.wdd` files:

- RSC5 header and Deflate/zlib decompression with size caps.
- Drawable bounds, bounding sphere, non-null LOD count, model count.
- Shader names/effects and unique texture references.
- Geometry, vertex, index, and face totals.
- Drawable dictionaries: hash-named entries and aggregate totals.
- Highest-detail triangle meshes and an interactive model viewport.

Not implemented:

- Textures, normals, blend weights, matrix palettes, or skeleton animation.
- LZX or encrypted bodies.
- External GTA IV hash-to-name resolution.
- `.wft` fragments.

The parser is deliberately strict about pointers, counts, and bounds. A
corrupt or unsupported file reports a short reason instead of guessing.
