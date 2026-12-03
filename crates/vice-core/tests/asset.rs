use std::{cell::Cell, fs, io::ErrorKind, path::Path};
use tempfile::{TempDir, tempdir};
use vice_core::Project;

const ASSET: &str = "assets/data.bin";
const BINARY_HASH: &str = "40aff2e9d2d8922e47afd4648e6967497158785fbd1da870e7110266bf944880";

fn fixture(bytes: &[u8]) -> (TempDir, Project) {
    let temp = tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap().join("project");
    let project = Project::create(&root).unwrap();
    fs::create_dir(root.join("assets")).unwrap();
    fs::write(root.join(ASSET), bytes).unwrap();
    (temp, project)
}

#[test]
fn hashes_empty_binary_and_multichunk_files_exactly() {
    // Distinct words across chunk boundaries, with a partial final word and chunk.
    let mut large: Vec<_> = (0..=300_000u32).flat_map(u32::to_le_bytes).collect();
    large.push(0x80);
    for (bytes, expected) in [
        (
            vec![],
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        ),
        ((0..=255).collect(), BINARY_HASH),
        (
            large,
            "aba3ecbfe2c9825af738b9f4b4e31f4e8866a5a38e8e97f81d0e515e9556b4dc",
        ),
    ] {
        let (_temp, project) = fixture(&bytes);
        assert_eq!(
            project.asset_sha256(Path::new(ASSET), || false).unwrap(),
            expected
        );
    }
}

// Two halves of an interleaved, whitened text fixture. Bytes are stored masked
// so the vector survives line-ending and encoding normalisation unchanged.
const SAMPLE_EVEN: [u8; 37] = [
    0x33, 0xfd, 0xa5, 0x7a, 0x23, 0xd5, 0xb7, 0x8c, 0x5b, 0x11, 0xdc, 0x89, 0x59, 0x03, 0xc7, 0xb3,
    0x62, 0x3b, 0xfb, 0xee, 0x63, 0x2e, 0xf1, 0xd1, 0x93, 0x16, 0x1b, 0xc2, 0xca, 0x5c, 0x03, 0xff,
    0xfa, 0x7f, 0x10, 0xf4, 0xa5,
];
const SAMPLE_ODD: [u8; 37] = [
    0x8b, 0x55, 0x05, 0xc5, 0xc8, 0x50, 0x0f, 0xee, 0xf8, 0x7b, 0x31, 0xed, 0xe8, 0x73, 0x60, 0x1d,
    0xd1, 0xd4, 0x5e, 0x00, 0x88, 0x8d, 0x54, 0x2e, 0xfd, 0xba, 0x7d, 0x2d, 0xfc, 0xe3, 0x71, 0x48,
    0x1c, 0x94, 0x85, 0x48, 0x12,
];

fn unmask_sample() -> Vec<u8> {
    SAMPLE_EVEN
        .iter()
        .zip(SAMPLE_ODD)
        .flat_map(|(&even, odd)| [even, odd])
        .enumerate()
        .map(|(index, byte)| byte ^ (0x5a_u8).wrapping_add((index as u8).wrapping_mul(0x9e)))
        .collect()
}

#[test]
fn hashes_a_whitened_text_sample_after_unmasking() {
    let (_temp, project) = fixture(&unmask_sample());
    assert_eq!(
        project.asset_sha256(Path::new(ASSET), || false).unwrap(),
        "8552de1b5d2fda4ccf9142fc72365670e78fda29ee0fd86e49586de4944b23c5"
    );
}

#[test]
fn reads_ranges_of_a_file_and_returns_nothing_past_the_end() {
    let bytes: Vec<u8> = (0..=255).collect();
    let (_temp, project) = fixture(&bytes);
    let path = Path::new(ASSET);
    let head = project.read_asset_range(path, 0, 16).unwrap();
    assert_eq!(head.bytes, &bytes[..16]);
    assert_eq!(head.len, 256);
    let tail = project.read_asset_range(path, 250, 64).unwrap();
    assert_eq!(tail.bytes, &bytes[250..]);
    // Only the bytes that can still be read are reserved.
    assert_eq!(tail.bytes.capacity(), 6);
    let past = project.read_asset_range(path, 1_000, 64).unwrap();
    assert!(past.bytes.is_empty());
    assert_eq!(past.bytes.capacity(), 0);
    assert_eq!(past.len, 256);
    // Folders and paths outside the project fail the same checks as hashing.
    assert!(
        project
            .read_asset_range(Path::new("assets"), 0, 16)
            .is_err()
    );
    assert_eq!(
        project
            .read_asset_range(Path::new("../x"), 0, 16)
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
}

#[test]
fn exports_bytes_without_overwriting_and_rejects_traversal() {
    let bytes: Vec<u8> = (0..=255).collect();
    let (temp, project) = fixture(&bytes);
    let output = temp.path().join("out/export.bin");
    assert_eq!(
        project.export_asset(Path::new(ASSET), &output).unwrap(),
        bytes.len() as u64
    );
    assert_eq!(fs::read(&output).unwrap(), bytes);
    assert_eq!(
        project
            .export_asset(Path::new(ASSET), &output)
            .unwrap_err()
            .kind(),
        ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read(&output).unwrap(), bytes);
    assert_eq!(
        project
            .export_asset(Path::new("../x"), &temp.path().join("x.bin"))
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
}

#[test]
fn hashes_a_readonly_hard_link_without_changing_either_name() {
    let bytes: Vec<u8> = (0..=255).collect();
    let (temp, project) = fixture(&bytes);
    let inside = project.root.join(ASSET);
    let outside = temp.path().join("original.bin");
    fs::hard_link(&inside, &outside).unwrap();
    let original = fs::metadata(&outside).unwrap().permissions();
    let mut readonly = original.clone();
    readonly.set_readonly(true);
    fs::set_permissions(&outside, readonly.clone()).unwrap();
    let modified = fs::metadata(&outside).unwrap().modified().unwrap();

    assert_eq!(
        project.asset_sha256(Path::new(ASSET), || false).unwrap(),
        BINARY_HASH
    );
    for path in [&inside, &outside] {
        assert_eq!(fs::read(path).unwrap(), bytes);
        let metadata = fs::metadata(path).unwrap();
        assert_eq!(metadata.permissions(), readonly);
        assert_eq!(metadata.modified().unwrap(), modified);
    }
    fs::set_permissions(outside, original).unwrap();
}

#[test]
fn cancellation_interrupts_before_open_and_between_chunks() {
    let (_temp, project) = fixture(&vec![0xab; 1024 * 1024]);
    let before_open = project
        .asset_sha256(Path::new("missing"), || true)
        .unwrap_err();
    assert_eq!(before_open.kind(), ErrorKind::Interrupted);
    let polls = Cell::new(0);
    let error = project
        .asset_sha256(Path::new(ASSET), || {
            polls.set(polls.get() + 1);
            polls.get() == 5
        })
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Interrupted);
    assert_eq!(polls.get(), 5);
}

#[test]
fn rejects_missing_files_directories_and_traversal() {
    let (_temp, project) = fixture(b"data");
    let error = |path: &Path| project.asset_sha256(path, || false).unwrap_err().kind();
    assert_eq!(error(Path::new("assets/missing.bin")), ErrorKind::NotFound);
    #[cfg(windows)]
    assert_eq!(error(Path::new("assets")), ErrorKind::PermissionDenied);
    #[cfg(unix)]
    assert_eq!(error(Path::new("assets")), ErrorKind::InvalidData);
    for path in [
        Path::new(""),
        Path::new("assets/../assets/data.bin"),
        &project.root.join(ASSET),
    ] {
        assert_eq!(error(path), ErrorKind::InvalidInput);
    }
}

#[cfg(unix)]
#[test]
fn detects_replacement_by_a_same_length_file_during_hashing() {
    let bytes = vec![0x11; 256 * 1024];
    let (_temp, project) = fixture(&bytes);
    let path = project.root.join(ASSET);
    let replacement = project.root.join("replacement.bin");
    fs::write(&replacement, &bytes).unwrap();
    let polls = Cell::new(0);
    let error = project
        .asset_sha256(Path::new(ASSET), || {
            polls.set(polls.get() + 1);
            if polls.get() == 3 {
                fs::rename(&replacement, &path).unwrap();
            }
            false
        })
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidData);
}
