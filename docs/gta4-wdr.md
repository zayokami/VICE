# GTA IV WDR (drawable) format notes

Researched 2026-12-06 for VICE's metadata reader. Layouts come from the
LibertyFlux GTA IV model reader and are cross-checked against the RSC5 format
notes used for WTD resources. No game archive was downloaded; VICE validates
the parser with a hand-built fixture that follows the documented layout.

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

## Models and geometries

- Each LOD collection item is a model.
- Model `+4` is a geometry pointer collection.
- Geometry fields: index count `+44`, face count `+48`, vertex count `+52`,
  primitive `+54` (D3D9 point through triangle fan), stride `+60`.
- VICE reads metadata only. Vertex and index buffers, matrix palettes, bounds
  per geometry, skeletons, embedded dictionaries, and rendering are not
  decoded yet.

## VICE scope

Implemented for `.wdr` files:

- RSC5 header and Deflate/zlib decompression with size caps.
- Drawable bounds, bounding sphere, non-null LOD count, model count.
- Shader names/effects and unique texture references.
- Geometry, vertex, index, and face totals.

Not implemented:

- `.wdd` drawable dictionaries and `.wft` fragments.
- Model preview or vertex/index decoding.
- LZX or encrypted bodies.
- Validation against a real Max Payne/GTA IV game archive.

The parser is deliberately strict about pointers, counts, and bounds. A
corrupt or unsupported file reports a short reason instead of guessing.
