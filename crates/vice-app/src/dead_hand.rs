//! The "dead hand" check: content from the CyberLeek GTA VI leak. Detection is
//! layered and read-only; the caller only warns and exits VICE, never deletes
//! files.
//!
//! Three layers run only for projects that declare GTA VI:
//! - exact SHA-256 of the five original media files;
//! - media metadata that survives re-encoding: the two known video durations
//!   and resolutions, and perceptual hashes of the three map images;
//! - GTA VI title markers embedded in Xbox build executables and archives.

use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use vice_core::{EntryKind, Project};

/// Original files from the public CyberLeek leak inventory, with their exact
/// sizes. Re-encodes are caught by the metadata layers below.
const MOST_WANTED: [(&str, u64); 5] = [
    (
        "bbcb8f662b8f973e6c59a0a2c98c9cd361eee67bc7593eeada9a43f6211eab82",
        35_748_783,
    ),
    (
        "c2a2284d8b83b28f4fa4919e99b5f903bbea3925a35177357fe398a861a9a638",
        36_399_611,
    ),
    (
        "c5a07256f62f3ae37904540621f2b07d2f647fd10867b620622b3471910563f6",
        3_712_210,
    ),
    (
        "0d1f9f522b7cd5ac4e4b9702a73e1b7aaac86b3cbd4befb725c488fa4ff9bb12",
        787_106,
    ),
    (
        "b223c52138bc03a6fc4f27ab0dd58f95cf7ae173efb948a452ea7bf5b552cbac",
        922_561,
    ),
];

/// The two leaked gameplay clips: duration in seconds and frame size. Container
/// metadata is not changed by an ordinary re-encode, so this catches copies
/// whose bytes no longer match.
const KNOWN_VIDEOS: [(f64, u32, u32); 2] = [(69.001, 2560, 1440), (68.000, 1920, 1080)];
// Leaked videos are matched at their exact frame size and within one frame of
// their duration; wider windows caught ordinary 68-second 1080p recordings.
const VIDEO_DURATION_SLACK: f64 = 0.01;

/// 64-bit dHash and aHash pairs for the three leaked map images, from the same
/// public research. A small Hamming distance survives re-compression, scaling,
/// and the promotional watermarks.
const KNOWN_IMAGES: [(u64, u64); 3] = [
    (0x8c8c_2b87_2787_2662, 0x191f_febf_ff1c_08cc),
    (0x921a_0e87_97cf_8c2c, 0x053f_7cbc_fff8_f8f0),
    (0x3263_813c_6983_6637, 0x604f_0f3f_f7fe_fc60),
];
const IMAGE_HAMMING_DISTANCE: u32 = 12;
const MIN_IMAGE_PIXELS: u64 = 200_000;
const MAX_IMAGE_BYTES: u64 = 64 * 1024 * 1024;
const IMAGE_HEAD_BYTES: u64 = 8 * 1024 * 1024;
const IMAGE_BUDGET: usize = 512;
const PIXEL_BUDGET: u64 = 1_000_000_000;

const MAX_MOOV_BYTES: u64 = 16 * 1024 * 1024;
const MAX_MARKER_BYTES: u64 = 4 * 1024 * 1024;
const MAX_BOX_STEPS: usize = 64;
/// Entries larger than this are not pulled out of an archive for inspection.
const MAX_ARCHIVE_ENTRY_BYTES: u64 = 128 * 1024 * 1024;

/// A released game never embeds these full titles in an Xbox build file; a
/// project or display name alone is not scanned.
const TITLE_MARKERS: [&str; 2] = ["Grand Theft Auto VI", "Grand Theft Auto 6"];
/// Accepted only when the file itself is an Xbox executable container.
const SHORT_TITLE_MARKERS: [&str; 2] = ["GTA VI", "GTAVI"];
const XBOX_MARKERS: [&str; 4] = ["XEX2", "xgameruntime", "Durango", "Scarlett"];
/// The project's working codename. Only used for archives that use an RPF
/// version VICE does not recognise, where a released game is ruled out.
const CODENAME_MARKER: &str = "Americas";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WantedFile {
    /// Project-relative path of the wanted file: the suspect was last seen on foot.
    pub suspect_last_seen_on_foot: PathBuf,
}

struct ImageBudget {
    images: usize,
    pixels: u64,
}

impl ImageBudget {
    fn new() -> Self {
        Self {
            images: IMAGE_BUDGET,
            pixels: PIXEL_BUDGET,
        }
    }

    fn take(&mut self, pixels: u64) -> bool {
        if self.images == 0 || self.pixels < pixels {
            return false;
        }
        self.images -= 1;
        self.pixels -= pixels;
        true
    }
}

/// Runs every plate check over a project. `Err(())` means an I/O failure hid
/// part of the project; the caller retries instead of treating it as clean.
pub fn run_plates_check(
    project: &Project,
    cancelled: impl Fn() -> bool,
) -> Result<Option<WantedFile>, ()> {
    let dragnet = project.walk(&cancelled).map_err(|_| ())?;
    let mut budget = ImageBudget::new();
    for suspect in dragnet.entries {
        if suspect.kind != EntryKind::File || cancelled() {
            continue;
        }
        let Some(bounty) = suspect.bytes else {
            continue;
        };
        if let Some(wanted) =
            hash_plate(project, &suspect.relative, bounty, &MOST_WANTED, &cancelled)?
        {
            return Ok(Some(wanted));
        }
        if let Some(wanted) =
            media_plate(project, &suspect.relative, bounty, &mut budget, &cancelled)
        {
            return Ok(Some(wanted));
        }
        if let Some(wanted) = build_plate(project, &suspect.relative, bounty, &cancelled) {
            return Ok(Some(wanted));
        }
        if suspect
            .relative
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("rpf"))
            && let Some(wanted) = archive_plate(project, &suspect.relative, &mut budget, &cancelled)
        {
            return Ok(Some(wanted));
        }
    }
    Ok(None)
}

/// Compatibility wrapper for tests that only need a hit.
#[cfg(test)]
pub fn run_plates(project: &Project, cancelled: impl Fn() -> bool) -> Option<WantedFile> {
    run_plates_check(project, cancelled).ok().flatten()
}

/// Exact-hash layer, kept separate so tests can supply their own rap sheet.
#[cfg(test)]
fn run_plates_with(
    project: &Project,
    rap_sheet: &[(&str, u64)],
    cancelled: impl Fn() -> bool,
) -> Option<WantedFile> {
    let dragnet = project.walk(&cancelled).ok()?;
    for suspect in dragnet.entries {
        if suspect.kind != EntryKind::File {
            continue;
        }
        let Some(bounty) = suspect.bytes else {
            continue;
        };
        if let Some(wanted) = hash_plate(project, &suspect.relative, bounty, rap_sheet, &cancelled)
            .ok()
            .flatten()
        {
            return Some(wanted);
        }
    }
    None
}

/// The file size is a cheap filter, so only known sizes are ever hashed. Two
/// reads (LSPD then FIB) reject a file that changes between them.
fn hash_plate(
    project: &Project,
    relative: &Path,
    bounty: u64,
    rap_sheet: &[(&str, u64)],
    cancelled: &impl Fn() -> bool,
) -> Result<Option<WantedFile>, ()> {
    let Some((warrant, _)) = rap_sheet.iter().find(|(_, size)| *size == bounty) else {
        return Ok(None);
    };
    if cancelled() {
        return Ok(None);
    }
    let lspd_scan = project.asset_sha256(relative, cancelled).map_err(|_| ())?;
    if !lspd_scan.eq_ignore_ascii_case(warrant) {
        return Ok(None);
    }
    if cancelled() {
        return Ok(None);
    }
    let fib_scan = project.asset_sha256(relative, cancelled).map_err(|_| ())?;
    Ok(fib_scan.eq_ignore_ascii_case(warrant).then(|| WantedFile {
        suspect_last_seen_on_foot: relative.to_owned(),
    }))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MediaKind {
    Image,
    Video,
}

fn media_kind(head: &[u8]) -> Option<MediaKind> {
    if head.starts_with(b"\x89PNG\r\n\x1a\n")
        || head.starts_with(&[0xFF, 0xD8, 0xFF])
        || head.starts_with(b"GIF87a")
        || head.starts_with(b"GIF89a")
        || head.starts_with(b"BM")
        || (head.len() >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"WEBP")
    {
        return Some(MediaKind::Image);
    }
    if head.len() >= 8 && &head[4..8] == b"ftyp" {
        return Some(MediaKind::Video);
    }
    None
}

fn media_plate(
    project: &Project,
    relative: &Path,
    bounty: u64,
    budget: &mut ImageBudget,
    cancelled: &impl Fn() -> bool,
) -> Option<WantedFile> {
    let extension = relative
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let kind = match extension.as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif" => Some(MediaKind::Image),
        "mp4" | "m4v" | "mov" => Some(MediaKind::Video),
        _ => {
            // A renamed or extensionless file is still recognised by its magic.
            let head = project.read_asset_range(relative, 0, 32).ok()?.bytes;
            media_kind(&head)
        }
    }?;
    match kind {
        MediaKind::Image => image_plate(project, relative, bounty, budget, cancelled),
        MediaKind::Video => video_plate(project, relative, bounty, cancelled),
    }
}

fn image_plate(
    project: &Project,
    relative: &Path,
    bounty: u64,
    budget: &mut ImageBudget,
    cancelled: &impl Fn() -> bool,
) -> Option<WantedFile> {
    if !(16 * 1024..=MAX_IMAGE_BYTES).contains(&bounty) || cancelled() {
        return None;
    }
    // Dimensions come from a bounded header read. Small icons never get decoded.
    let head_len = bounty.min(IMAGE_HEAD_BYTES) as usize;
    let head = project.read_asset_range(relative, 0, head_len).ok()?.bytes;
    if cancelled() {
        return None;
    }
    let bytes = project
        .read_asset_range(relative, 0, bounty as usize)
        .ok()?
        .bytes;
    image_bytes(&head, &bytes, budget)
        .is_some()
        .then(|| WantedFile {
            suspect_last_seen_on_foot: relative.to_owned(),
        })
}

/// The perceptual image layer over bytes that may come from a file or an
/// archive entry.
fn image_bytes(head: &[u8], bytes: &[u8], budget: &mut ImageBudget) -> Option<()> {
    let reader = image::ImageReader::new(Cursor::new(head))
        .with_guessed_format()
        .ok()?;
    let (width, height) = reader.into_dimensions().ok()?;
    let pixels = u64::from(width) * u64::from(height);
    // The image crate rejects allocations above 512 MiB; skip those before
    // consuming the shared pixel budget so later images still get checked.
    if pixels.saturating_mul(4) > 512 * 1024 * 1024
        || pixels < MIN_IMAGE_PIXELS
        || !budget.take(pixels)
    {
        return None;
    }
    let image = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()?;
    let (dhash, ahash) = image_hashes(&image);
    wanted_image_hash(dhash, ahash).then_some(())
}

fn wanted_image_hash(dhash: u64, ahash: u64) -> bool {
    KNOWN_IMAGES.iter().any(|(known_d, known_a)| {
        hamming(dhash, *known_d) <= IMAGE_HAMMING_DISTANCE
            && hamming(ahash, *known_a) <= IMAGE_HAMMING_DISTANCE
    })
}

/// Standard 64-bit dHash (9×8) and aHash (8×8), matching the order used by the
/// widely used Python imagehash implementation that produced the references.
fn image_hashes(image: &image::DynamicImage) -> (u64, u64) {
    use image::imageops::FilterType;

    let luma = image.to_luma8();
    let difference = image::imageops::resize(&luma, 9, 8, FilterType::Lanczos3);
    let mut dhash = [0u8; 8];
    for y in 0..8 {
        for x in 0..8 {
            if difference.get_pixel(x, y)[0] > difference.get_pixel(x + 1, y)[0] {
                let index = (y * 8 + x) as usize;
                dhash[index / 8] |= 1 << (index % 8);
            }
        }
    }

    let average = image::imageops::resize(&luma, 8, 8, FilterType::Lanczos3);
    let mean = average
        .pixels()
        .map(|pixel| u64::from(pixel[0]))
        .sum::<u64>()
        / 64;
    let mut ahash = [0u8; 8];
    for y in 0..8 {
        for x in 0..8 {
            if u64::from(average.get_pixel(x, y)[0]) > mean {
                let index = (y * 8 + x) as usize;
                ahash[index / 8] |= 1 << (index % 8);
            }
        }
    }
    (u64::from_be_bytes(dhash), u64::from_be_bytes(ahash))
}

fn hamming(left: u64, right: u64) -> u32 {
    (left ^ right).count_ones()
}

fn video_plate(
    project: &Project,
    relative: &Path,
    bounty: u64,
    cancelled: &impl Fn() -> bool,
) -> Option<WantedFile> {
    if bounty < 64 || cancelled() {
        return None;
    }
    let (duration, width, height) = video_metadata(project, relative, bounty, cancelled)?;
    let wanted = KNOWN_VIDEOS
        .iter()
        .any(|(known_duration, known_width, known_height)| {
            (duration - known_duration).abs() <= VIDEO_DURATION_SLACK
                && width == *known_width
                && height == *known_height
        });
    wanted.then(|| WantedFile {
        suspect_last_seen_on_foot: relative.to_owned(),
    })
}

/// Reads only the `moov` box, so the file is never loaded whole.
fn video_metadata(
    project: &Project,
    relative: &Path,
    bounty: u64,
    cancelled: &impl Fn() -> bool,
) -> Option<(f64, u32, u32)> {
    let mut offset = 0u64;
    for _ in 0..MAX_BOX_STEPS {
        if offset + 8 > bounty || cancelled() {
            return None;
        }
        let head = project.read_asset_range(relative, offset, 16).ok()?.bytes;
        let (size, kind, header) = box_header_at(&head, bounty - offset)?;
        if &kind == b"moov" {
            let payload = size.checked_sub(header)?;
            if payload > MAX_MOOV_BYTES {
                return None;
            }
            let bytes = project
                .read_asset_range(relative, offset + header, payload as usize)
                .ok()?
                .bytes;
            return parse_moov(&bytes);
        }
        offset = offset.checked_add(size)?;
    }
    None
}

/// The same `moov` walk over bytes already read from an archive.
fn video_metadata_bytes(bytes: &[u8]) -> Option<(f64, u32, u32)> {
    let length = bytes.len() as u64;
    let mut offset = 0u64;
    for _ in 0..MAX_BOX_STEPS {
        if offset + 8 > length {
            return None;
        }
        let (size, kind, header) = box_header_at(&bytes[offset as usize..], length - offset)?;
        if &kind == b"moov" {
            let payload = size.checked_sub(header)?;
            if payload > MAX_MOOV_BYTES {
                return None;
            }
            let start = usize::try_from(offset + header).ok()?;
            let end = usize::try_from(offset + size).ok()?;
            return parse_moov(bytes.get(start..end)?);
        }
        offset = offset.checked_add(size)?;
    }
    None
}

fn video_bytes(bytes: &[u8]) -> Option<()> {
    if bytes.len() < 64 {
        return None;
    }
    let (duration, width, height) = video_metadata_bytes(bytes)?;
    KNOWN_VIDEOS
        .iter()
        .any(|(known_duration, known_width, known_height)| {
            (duration - known_duration).abs() <= VIDEO_DURATION_SLACK
                && width == *known_width
                && height == *known_height
        })
        .then_some(())
}

fn hash_bytes(bytes: &[u8]) -> bool {
    let Some((warrant, _)) = MOST_WANTED
        .iter()
        .find(|(_, size)| *size == bytes.len() as u64)
    else {
        return false;
    };
    let mut digest = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        let _ = write!(digest, "{byte:02x}");
    }
    digest.eq_ignore_ascii_case(warrant)
}

fn media_bytes(extension: &str, bytes: &[u8], budget: &mut ImageBudget) -> Option<()> {
    let kind = match extension {
        "png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif" => Some(MediaKind::Image),
        "mp4" | "m4v" | "mov" => Some(MediaKind::Video),
        _ => media_kind(&bytes[..bytes.len().min(32)]),
    }?;
    match kind {
        MediaKind::Image => {
            let head_len = bytes.len().min(IMAGE_HEAD_BYTES as usize);
            image_bytes(&bytes[..head_len], bytes, budget)
        }
        MediaKind::Video => video_bytes(bytes),
    }
}

fn build_bytes(name: &str, bytes: &[u8]) -> bool {
    let extension = Path::new(name)
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let executable = matches!(extension.as_str(), "exe" | "dll" | "pdb" | "xex" | "xbe");
    let container = matches!(
        extension.as_str(),
        "pkg" | "xvc" | "msixvc" | "appx" | "iso" | "xvd"
    );
    if !(executable || container) || bytes.len() < 1024 {
        return false;
    }
    let head = &bytes[..bytes.len().min(MAX_MARKER_BYTES as usize)];
    let full_title = contains_any(head, &TITLE_MARKERS);
    let short_title = contains_any(head, &SHORT_TITLE_MARKERS);
    let xbox = contains_any(head, &XBOX_MARKERS);
    if full_title {
        return xbox || container;
    }
    extension == "xex" && short_title && (xbox || container)
}

/// Scans the entries of a plain RPF7 archive for the known leak media. The
/// archive itself is walked by the caller as a regular file too.
fn archive_plate(
    project: &Project,
    relative: &Path,
    budget: &mut ImageBudget,
    cancelled: &impl Fn() -> bool,
) -> Option<WantedFile> {
    if cancelled() {
        return None;
    }
    let archive = crate::rpf::parse_file(&project.root.join(relative)).ok()?;
    for entry in archive.entries.iter().skip(1) {
        if cancelled() {
            return None;
        }
        let extension = Path::new(&entry.name)
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let mut media = matches!(
            extension.as_str(),
            "png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif" | "mp4" | "m4v" | "mov"
        );
        let build = matches!(
            extension.as_str(),
            "exe"
                | "dll"
                | "pdb"
                | "xex"
                | "xbe"
                | "pkg"
                | "xvc"
                | "msixvc"
                | "appx"
                | "iso"
                | "xvd"
        );
        let Some(spec) = entry.extract_spec() else {
            continue;
        };
        if spec.encrypted || spec.resource || spec.output_size as u64 > MAX_ARCHIVE_ENTRY_BYTES {
            continue;
        }
        if !media && !build {
            // Media hidden under another extension is sniffed from its magic.
            if spec.output_size < 16 * 1024 {
                continue;
            }
            let Ok(head) = project.read_asset_range(relative, spec.offset, 32) else {
                continue;
            };
            if media_kind(&head.bytes).is_none() {
                continue;
            }
            media = true;
        }
        let Ok(raw) = project.read_asset_range(relative, spec.offset, spec.stored_size as usize)
        else {
            continue;
        };
        if raw.bytes.len() < spec.stored_size as usize {
            continue;
        }
        let Ok(bytes) = crate::rpf::prepare_extracted(&spec, &raw.bytes, archive.header.version)
        else {
            continue;
        };
        if hash_bytes(&bytes)
            || (media && media_bytes(&extension, &bytes, budget).is_some())
            || (build && build_bytes(&entry.name, &bytes))
        {
            return Some(WantedFile {
                suspect_last_seen_on_foot: relative.to_owned(),
            });
        }
    }
    None
}

fn box_header_at(data: &[u8], remaining: u64) -> Option<(u64, [u8; 4], u64)> {
    if data.len() < 8 {
        return None;
    }
    let mut size = u64::from(u32::from_be_bytes(data[0..4].try_into().ok()?));
    let kind = [data[4], data[5], data[6], data[7]];
    let mut header = 8u64;
    if size == 1 {
        if data.len() < 16 {
            return None;
        }
        size = u64::from_be_bytes(data[8..16].try_into().ok()?);
        header = 16;
    } else if size == 0 {
        size = remaining;
    }
    (size >= header && size <= remaining).then_some((size, kind, header))
}

fn parse_moov(data: &[u8]) -> Option<(f64, u32, u32)> {
    let mut duration = None;
    let mut width = 0u32;
    let mut height = 0u32;
    let mut offset = 0usize;
    while offset + 8 <= data.len() {
        let remaining = (data.len() - offset) as u64;
        let (size, kind, header) = box_header_at(&data[offset..], remaining)?;
        let end = offset.checked_add(usize::try_from(size).ok()?)?;
        if end > data.len() {
            break;
        }
        let payload = &data[offset + header as usize..end];
        match &kind {
            b"mvhd" => duration = parse_mvhd(payload),
            b"trak" => {
                if let Some((track_width, track_height)) = parse_trak(payload) {
                    width = width.max(track_width);
                    height = height.max(track_height);
                }
            }
            _ => {}
        }
        offset = end;
    }
    duration.map(|duration| (duration, width, height))
}

fn parse_mvhd(payload: &[u8]) -> Option<f64> {
    let version = *payload.first()?;
    let (timescale, duration) = if version == 1 {
        if payload.len() < 32 {
            return None;
        }
        (
            u32::from_be_bytes(payload[20..24].try_into().ok()?),
            u64::from_be_bytes(payload[24..32].try_into().ok()?),
        )
    } else {
        if payload.len() < 20 {
            return None;
        }
        (
            u32::from_be_bytes(payload[12..16].try_into().ok()?),
            u64::from(u32::from_be_bytes(payload[16..20].try_into().ok()?)),
        )
    };
    if timescale == 0 {
        return None;
    }
    Some(duration as f64 / f64::from(timescale))
}

fn parse_trak(payload: &[u8]) -> Option<(u32, u32)> {
    let mut offset = 0usize;
    while offset + 8 <= payload.len() {
        let remaining = (payload.len() - offset) as u64;
        let (size, kind, header) = box_header_at(&payload[offset..], remaining)?;
        let end = offset.checked_add(usize::try_from(size).ok()?)?;
        if end > payload.len() {
            break;
        }
        if &kind == b"tkhd" {
            return parse_tkhd(&payload[offset + header as usize..end]);
        }
        offset = end;
    }
    None
}

fn parse_tkhd(payload: &[u8]) -> Option<(u32, u32)> {
    let version = *payload.first()?;
    let width_offset = if version == 1 { 88 } else { 76 };
    let height_offset = width_offset + 4;
    if payload.len() < height_offset + 4 {
        return None;
    }
    let width = u32::from_be_bytes(payload[width_offset..width_offset + 4].try_into().ok()?) >> 16;
    let height =
        u32::from_be_bytes(payload[height_offset..height_offset + 4].try_into().ok()?) >> 16;
    (width > 0 && height > 0).then_some((width, height))
}

/// Xbox build executables and console containers carrying the full GTA VI
/// title, and RPF archives from an unrecognised (post-release) RPF version.
fn build_plate(
    project: &Project,
    relative: &Path,
    bounty: u64,
    cancelled: &impl Fn() -> bool,
) -> Option<WantedFile> {
    let extension = relative
        .extension()
        .and_then(|extension| extension.to_str())?
        .to_ascii_lowercase();
    let executable = matches!(extension.as_str(), "exe" | "dll" | "pdb" | "xex" | "xbe");
    let container = matches!(
        extension.as_str(),
        "pkg" | "xvc" | "msixvc" | "appx" | "iso" | "xvd"
    );
    let archive = extension == "rpf";
    if !(executable || container || archive) || bounty < 1024 || cancelled() {
        return None;
    }
    let archive_hint = if archive {
        let hint = should_scan_archive(project, relative, cancelled)?;
        if !hint.scan {
            return None;
        }
        Some(hint)
    } else {
        None
    };
    let chunks = marker_chunks(project, relative, bounty, cancelled)?;
    let full_title = chunks
        .iter()
        .any(|chunk| contains_any(chunk, &TITLE_MARKERS));
    let short_title = chunks
        .iter()
        .any(|chunk| contains_any(chunk, &SHORT_TITLE_MARKERS));
    let xbox = chunks
        .iter()
        .any(|chunk| contains_any(chunk, &XBOX_MARKERS));
    if archive {
        let hint = archive_hint.expect("set for archives");
        let codename = (hint.unknown_version || hint.gta_name)
            && chunks
                .iter()
                .any(|chunk| contains_any(chunk, &[CODENAME_MARKER]));
        return (full_title || codename).then(|| WantedFile {
            suspect_last_seen_on_foot: relative.to_owned(),
        });
    }
    if !full_title && !(short_title && extension == "xex") {
        return None;
    }
    (xbox || container).then(|| WantedFile {
        suspect_last_seen_on_foot: relative.to_owned(),
    })
}

struct ArchiveHint {
    scan: bool,
    unknown_version: bool,
    gta_name: bool,
}

fn should_scan_archive(
    project: &Project,
    relative: &Path,
    cancelled: &impl Fn() -> bool,
) -> Option<ArchiveHint> {
    if cancelled() {
        return None;
    }
    let name = relative
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let gta_name = ["gta6", "gtavi", "gta_vi", "gta vi"]
        .iter()
        .any(|needle| name.contains(needle));
    let codename_name = name.contains("americas");
    let head = project.read_asset_range(relative, 0, 16).ok()?.bytes;
    let magic = u32::from_le_bytes(head.get(0..4)?.try_into().ok()?);
    let known = [
        crate::rpf::RPF2_MAGIC,
        crate::rpf::RPF3_MAGIC,
        crate::rpf::RPF4_MAGIC,
        crate::rpf::RPF6_MAGIC,
        crate::rpf::RPF7_MAGIC,
        crate::rpf::RPF8_MAGIC,
    ];
    let bytes = head.get(0..4)?;
    let looks_rpf = (&bytes[..3] == b"RPF" && bytes[3].is_ascii_digit())
        || (&bytes[1..] == b"FPR" && bytes[0].is_ascii_digit());
    if known.contains(&magic) {
        Some(ArchiveHint {
            scan: gta_name || codename_name,
            unknown_version: false,
            gta_name,
        })
    } else if looks_rpf {
        Some(ArchiveHint {
            scan: true,
            unknown_version: true,
            gta_name,
        })
    } else {
        Some(ArchiveHint {
            scan: false,
            unknown_version: false,
            gta_name,
        })
    }
}

fn marker_chunks(
    project: &Project,
    relative: &Path,
    bounty: u64,
    cancelled: &impl Fn() -> bool,
) -> Option<Vec<Vec<u8>>> {
    let mut chunks = Vec::new();
    let head_len = bounty.min(MAX_MARKER_BYTES) as usize;
    chunks.push(project.read_asset_range(relative, 0, head_len).ok()?.bytes);
    if bounty > MAX_MARKER_BYTES && !cancelled() {
        let tail_len = bounty.min(MAX_MARKER_BYTES);
        chunks.push(
            project
                .read_asset_range(relative, bounty - tail_len, tail_len as usize)
                .ok()?
                .bytes,
        );
    }
    Some(chunks)
}

fn contains_any(bytes: &[u8], markers: &[&str]) -> bool {
    markers
        .iter()
        .any(|marker| contains_ascii(bytes, marker.as_bytes()) || contains_utf16le(bytes, marker))
}

fn contains_ascii(bytes: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && bytes
            .windows(needle.len())
            .any(|window| window.eq_ignore_ascii_case(needle))
}

fn contains_utf16le(bytes: &[u8], needle: &str) -> bool {
    let pattern = needle
        .bytes()
        .flat_map(|byte| [byte.to_ascii_lowercase(), 0])
        .collect::<Vec<_>>();
    !pattern.is_empty()
        && bytes.windows(pattern.len()).any(|window| {
            window
                .iter()
                .zip(&pattern)
                .all(|(byte, expected)| byte.to_ascii_lowercase() == *expected)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn finds_a_known_file_without_hashing_unrelated_sizes() {
        let temp = tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let bytes = b"cyberleek test payload";
        fs::write(project.root.join("clip.mp4"), bytes).unwrap();
        let fingerprint = project
            .asset_sha256(std::path::Path::new("clip.mp4"), || false)
            .unwrap();
        let rap_sheet = [(fingerprint.as_str(), bytes.len() as u64)];
        let wanted = run_plates_with(&project, &rap_sheet, || false).expect("the hit");
        assert_eq!(
            wanted.suspect_last_seen_on_foot,
            std::path::Path::new("clip.mp4")
        );
        assert_eq!(run_plates_with(&project, &[], || false), None);
    }

    #[test]
    fn a_size_match_with_a_different_hash_is_ignored() {
        let temp = tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        fs::write(project.root.join("clip.mp4"), b"not the leaked bytes").unwrap();
        let rap_sheet = [(
            "0000000000000000000000000000000000000000000000000000000000000000",
            20,
        )];
        assert_eq!(run_plates_with(&project, &rap_sheet, || false), None);
    }

    #[test]
    fn cancellation_stops_the_scan() {
        let temp = tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        fs::write(project.root.join("clip.mp4"), b"anything").unwrap();
        let rap_sheet = [(
            "0000000000000000000000000000000000000000000000000000000000000000",
            8,
        )];
        assert_eq!(run_plates_with(&project, &rap_sheet, || true), None);
    }

    #[test]
    fn a_reencoded_video_is_matched_by_container_metadata() {
        let temp = tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        fs::write(
            project.root.join("driving.mp4"),
            sample_mp4(68.0, 1920, 1080),
        )
        .unwrap();
        let wanted = run_plates(&project, || false).expect("the re-encode");
        assert_eq!(
            wanted.suspect_last_seen_on_foot,
            std::path::Path::new("driving.mp4")
        );

        fs::write(project.root.join("other.mp4"), sample_mp4(42.0, 1920, 1080)).unwrap();
        fs::remove_file(project.root.join("driving.mp4")).unwrap();
        assert_eq!(run_plates(&project, || false), None);
    }

    #[test]
    fn the_known_map_hashes_match_within_the_threshold() {
        assert!(wanted_image_hash(
            0x8c8c_2b87_2787_2662,
            0x191f_febf_ff1c_08cc
        ));
        assert!(wanted_image_hash(
            0x8c8c_2b87_2787_2662 ^ 0b11,
            0x191f_febf_ff1c_08cc ^ 0b1
        ));
        assert!(wanted_image_hash(
            0x3263_813c_6983_6637,
            0x604f_0f3f_f7fe_fc60
        ));
        assert!(!wanted_image_hash(0, 0));
    }

    #[test]
    fn a_reencoded_map_keeps_close_hashes() {
        let original = image::DynamicImage::ImageLuma8(map_like_image(1200, 900));
        let (dhash, ahash) = image_hashes(&original);
        let resized = image::imageops::resize(
            original.as_luma8().unwrap(),
            900,
            675,
            image::imageops::FilterType::Lanczos3,
        );
        let (dhash_resized, ahash_resized) =
            image_hashes(&image::DynamicImage::ImageLuma8(resized));
        assert!(hamming(dhash, dhash_resized) <= IMAGE_HAMMING_DISTANCE);
        assert!(hamming(ahash, ahash_resized) <= IMAGE_HAMMING_DISTANCE);
    }

    #[test]
    fn xbox_builds_with_the_full_title_are_rejected() {
        let temp = tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let mut build = b"XEX2".to_vec();
        build.extend(
            "Grand Theft Auto VI"
                .encode_utf16()
                .flat_map(u16::to_le_bytes),
        );
        build.resize(4096, 0);
        fs::write(project.root.join("default.xex"), &build).unwrap();
        assert_eq!(
            run_plates(&project, || false).map(|hit| hit.suspect_last_seen_on_foot),
            Some(std::path::Path::new("default.xex").to_owned())
        );
    }

    #[test]
    fn a_plain_gta_vi_readme_is_not_a_build_file() {
        let temp = tempdir().unwrap();
        let project = Project::create(&temp.path().join("demo")).unwrap();
        let mut text = b"Grand Theft Auto VI notes".to_vec();
        text.extend("XEX2 xgameruntime".as_bytes());
        fs::write(project.root.join("notes.txt"), text).unwrap();
        assert_eq!(run_plates(&project, || false), None);
    }

    /// Minimal MP4: ftyp + moov(mvhd + trak(tkhd)) with the given duration and
    /// track size. Enough for the metadata reader, not a playable file.
    fn sample_mp4(seconds: f64, width: u32, height: u32) -> Vec<u8> {
        let timescale = 1000u32;
        let duration = (seconds * f64::from(timescale)).round() as u32;

        let mut mvhd = vec![0u8; 100];
        mvhd[0] = 0;
        mvhd[12..16].copy_from_slice(&timescale.to_be_bytes());
        mvhd[16..20].copy_from_slice(&duration.to_be_bytes());
        let mvhd = boxed(*b"mvhd", mvhd);

        let mut tkhd = vec![0u8; 84];
        tkhd[0] = 0;
        tkhd[76..80].copy_from_slice(&(width << 16).to_be_bytes());
        tkhd[80..84].copy_from_slice(&(height << 16).to_be_bytes());
        let tkhd = boxed(*b"tkhd", tkhd);
        let trak = boxed(*b"trak", tkhd);

        let mut moov = Vec::new();
        moov.extend(mvhd);
        moov.extend(trak);
        let moov = boxed(*b"moov", moov);

        let mut ftyp = b"isom".to_vec();
        ftyp.extend(0u32.to_be_bytes());
        ftyp.extend(b"isom");
        let ftyp = boxed(*b"ftyp", ftyp);

        let mut file = Vec::new();
        file.extend(ftyp);
        file.extend(moov);
        file
    }

    fn boxed(kind: [u8; 4], payload: Vec<u8>) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + payload.len());
        out.extend(((payload.len() + 8) as u32).to_be_bytes());
        out.extend(kind);
        out.extend(payload);
        out
    }

    fn map_like_image(width: u32, height: u32) -> image::ImageBuffer<image::Luma<u8>, Vec<u8>> {
        image::ImageBuffer::from_fn(width, height, |x, y| {
            let horizontal = u64::from(x) * 255 / u64::from(width.max(1));
            let vertical = u64::from(y) * 255 / u64::from(height.max(1));
            image::Luma([((horizontal + vertical) / 2) as u8])
        })
    }

    #[test]
    fn media_is_recognised_by_magic_not_only_by_extension() {
        assert_eq!(media_kind(b"\x89PNG\r\n\x1a\nrest"), Some(MediaKind::Image));
        assert_eq!(
            media_kind(b"\x00\x00\x00\x18ftypisom"),
            Some(MediaKind::Video)
        );
        assert_eq!(media_kind(b"plain text"), None);
    }

    #[test]
    fn build_markers_are_found_in_archive_entry_bytes() {
        let mut xex = b"XEX2".to_vec();
        xex.extend(std::iter::repeat_n(0u8, 2048));
        xex.extend_from_slice(b"Grand Theft Auto VI");
        assert!(build_bytes("build.xex", &xex));
        assert!(!build_bytes("readme.txt", &xex));
        let mut plain = vec![0u8; 2048];
        plain.extend_from_slice(b"Grand Theft Auto VI");
        assert!(!build_bytes("build.exe", &plain));
    }
}
