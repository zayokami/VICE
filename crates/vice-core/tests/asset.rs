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
