use std::{
    fs::{self, File, OpenOptions},
    io::ErrorKind,
    path::{Path, PathBuf},
};
use tempfile::{TempDir, tempdir};
use vice_core::{MANIFEST, Project};

fn fixture(bytes: &[u8]) -> (TempDir, Project, PathBuf) {
    let tmp = tempdir().unwrap();
    let project = Project::create(&tmp.path().join("Café Project")).unwrap();
    let relative = PathBuf::from("café/résumé.txt");
    let path = project.root.join(&relative);
    fs::create_dir(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
    (tmp, project, relative)
}

#[test]
fn round_trips_format_and_advances_baseline_after_each_save() {
    for bom in ["", "\u{feff}"] {
        for eol in ["\n", "\r\n"] {
            let initial = format!("{bom}café{eol}naïve");
            let (_tmp, project, relative) = fixture(initial.as_bytes());
            let path = project.root.join(&relative);
            let mut doc = project.open_text(&relative).unwrap();
            assert_eq!(doc.relative, relative);
            assert_eq!(doc.text, "café\nnaïve");
            project.save_text(&mut doc, "café\nnaïve").unwrap();
            assert_eq!(fs::read(&path).unwrap(), initial.as_bytes());
            for edit in ["A longer café note\r\n\r\n", "", "Another line 💡\n"] {
                project.save_text(&mut doc, edit).unwrap();
                let normalized = edit.replace("\r\n", "\n");
                assert_eq!(doc.text, normalized);
                assert_eq!(
                    fs::read(&path).unwrap(),
                    format!("{bom}{}", normalized.replace('\n', eol)).as_bytes()
                );
            }
        }
    }
}

#[test]
fn rejects_binary_invalid_utf8_and_ambiguous_line_endings() {
    let (_tmp, project, relative) = fixture(b"");
    let path = project.root.join(&relative);
    for bytes in [
        b"x\0y".as_slice(),
        b"\xef\xbb\xbf\xff",
        b"x\x1by",
        b"one\rtwo",
        b"\r\n\n",
    ] {
        fs::write(&path, bytes).unwrap();
        let error = project.open_text(&relative).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        if bytes == b"\r\n\n" {
            assert!(error.to_string().contains("mixed"));
        }
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
}

#[test]
fn limit_counts_encoded_bytes_including_signature_and_crlf() {
    const LIMIT: usize = 1024 * 1024;
    let (_tmp, project, relative) = fixture(b"\xef\xbb\xbf\r\n");
    let path = project.root.join(&relative);
    let mut doc = project.open_text(&relative).unwrap();
    let exact = "a".repeat(LIMIT - 5) + "\n";
    project.save_text(&mut doc, &exact).unwrap();
    let bytes = fs::read(&path).unwrap();
    assert_eq!(bytes.len(), LIMIT);
    assert_eq!(project.open_text(&relative).unwrap().text, exact);
    for bad_edit in [&(exact.clone() + "x"), "x\0", "x\r", "one\r\ntwo\n"] {
        assert!(project.save_text(&mut doc, bad_edit).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(doc.text, exact);
    }
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(LIMIT as u64 + 1)
        .unwrap();
    assert!(project.open_text(&relative).is_err());
    assert!(project.save_text(&mut doc, "short").is_err());
    assert_eq!(fs::metadata(path).unwrap().len(), LIMIT as u64 + 1);
}

#[test]
fn compares_real_bytes_even_if_length_and_timestamp_match() {
    let (_tmp, project, relative) = fixture(b"before");
    let path = project.root.join(&relative);
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    let mut doc = project.open_text(&relative).unwrap();
    doc.text = "unsaved buffer".into();
    fs::write(&path, b"change").unwrap();
    OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    assert!(project.save_text(&mut doc, "edit").is_err());
    assert_eq!(doc.text, "unsaved buffer");
    assert_eq!(fs::read(&path).unwrap(), b"change");
    fs::remove_file(&path).unwrap();
    assert_eq!(
        project.save_text(&mut doc, "edit").unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert!(!path.exists());
    assert_eq!(doc.text, "unsaved buffer");
    fs::write(&path, b"before").unwrap();
    project.save_text(&mut doc, "retry").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"retry");
}

#[test]
fn refuses_format_only_conflicts_and_stale_second_editor() {
    let (_tmp, project, relative) = fixture(b"x\r\n");
    let path = project.root.join(&relative);
    let mut doc = project.open_text(&relative).unwrap();
    for external in [b"x\n".as_slice(), b"\xef\xbb\xbfx\r\n"] {
        fs::write(&path, external).unwrap();
        assert!(project.save_text(&mut doc, "x\n").is_err());
        assert_eq!(fs::read(&path).unwrap(), external);
    }
    let mut first = project.open_text(&relative).unwrap();
    let mut second = project.open_text(&relative).unwrap();
    project.save_text(&mut first, "first").unwrap();
    assert!(project.save_text(&mut second, "second").is_err());
    assert_eq!(project.open_text(&relative).unwrap().text, "first");
}

#[test]
fn paths_and_project_identity_cannot_retarget_a_buffer() {
    let (tmp, project, relative) = fixture(b"source");
    for invalid in [
        Path::new(""),
        Path::new("../else"),
        Path::new("café/../café/résumé.txt"),
        Path::new("café"),
        tmp.path(),
    ] {
        assert!(project.open_text(invalid).is_err(), "{invalid:?}");
    }
    let mut doc = project.open_text(&relative).unwrap();
    let copied_root = tmp.path().join("copy");
    fs::create_dir_all(copied_root.join("café")).unwrap();
    fs::copy(project.root.join(MANIFEST), copied_root.join(MANIFEST)).unwrap();
    fs::write(copied_root.join(&relative), "source").unwrap();
    let copy = Project::open(&copied_root.join(MANIFEST)).unwrap();
    assert_eq!(copy.id, project.id);
    assert!(copy.save_text(&mut doc, "bad").is_err());
    assert_eq!(fs::read(copied_root.join(&relative)).unwrap(), b"source");
    doc.relative = "other.txt".into();
    fs::write(project.root.join(&doc.relative), "source").unwrap();
    assert!(project.save_text(&mut doc, "bad").is_err());
    assert_eq!(
        fs::read(project.root.join(&doc.relative)).unwrap(),
        b"source"
    );
}

#[test]
fn preserves_readonly_and_refuses_writes_through_hard_links() {
    let (tmp, project, relative) = fixture(b"original");
    let path = project.root.join(&relative);
    let mut doc = project.open_text(&relative).unwrap();
    let permissions = fs::metadata(&path).unwrap().permissions();
    let mut readonly = permissions.clone();
    readonly.set_readonly(true);
    fs::set_permissions(&path, readonly).unwrap();
    assert!(project.save_text(&mut doc, "bad").is_err());
    assert!(fs::metadata(&path).unwrap().permissions().readonly());
    fs::set_permissions(&path, permissions).unwrap();
    let external = tmp.path().join("external");
    fs::hard_link(&path, &external).unwrap();
    assert!(project.save_text(&mut doc, "bad").is_err());
    assert_eq!(fs::read(&external).unwrap(), b"original");
    assert_eq!(doc.text, "original");
}

#[cfg(windows)]
#[test]
fn dos_aliases_streams_and_parent_aliases_are_rejected() {
    let (_tmp, project, _) = fixture(b"origin");
    for path in [
        "café/CON.txt",
        "café/COM¹",
        "café/résumé.txt::$DATA",
        "café/résumé.txt.",
        "café/.. /vice.project.json",
        "C:relative",
    ] {
        assert_eq!(
            project.open_text(Path::new(path)).unwrap_err().kind(),
            ErrorKind::InvalidInput,
            "{path}"
        );
    }
}

#[cfg(windows)]
#[test]
fn saves_while_a_directory_watcher_and_a_shared_file_reader_are_open() {
    use std::os::windows::fs::OpenOptionsExt;
    let (_tmp, project, relative) = fixture(b"before");
    let path = project.root.join(&relative);
    let _watch = OpenOptions::new()
        .read(true)
        .custom_flags(0x0200_0000)
        .open(path.parent().unwrap())
        .unwrap();
    let _sync = OpenOptions::new()
        .write(true)
        .custom_flags(0x0200_0000)
        .open(&project.root)
        .unwrap();
    let _reader = File::open(&path).unwrap();
    let mut doc = project.open_text(&relative).unwrap();
    project.save_text(&mut doc, "after").unwrap();
    assert_eq!(fs::read(path).unwrap(), b"after");
}

#[cfg(windows)]
fn link_dir(target: &Path, link: &Path) {
    // Junctions also work for accounts without symlink privilege.
    let output = std::process::Command::new("cmd.exe")
        .args(["/d", "/c", "mklink", "/j"])
        .arg(link)
        .arg(target)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[cfg(unix)]
fn link_dir(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).unwrap();
}

#[test]
fn linked_parent_and_replaced_project_root_cannot_redirect_a_save() {
    let (tmp, project, relative) = fixture(b"baseline");
    let external = tmp.path().join("external");
    let original = tmp.path().join("original");
    fs::create_dir_all(external.join("café")).unwrap();
    fs::write(external.join(&relative), b"baseline").unwrap();
    let mut doc = project.open_text(&relative).unwrap();
    fs::rename(project.root.join("café"), &original).unwrap();
    link_dir(&external.join("café"), &project.root.join("café"));
    assert!(project.open_text(&relative).is_err());
    assert!(project.save_text(&mut doc, "wrong").is_err());
    fs::rename(&project.root, tmp.path().join("moved")).unwrap();
    link_dir(&external, &project.root);
    assert!(project.open_text(&relative).is_err());
    assert!(project.save_text(&mut doc, "wrong").is_err());
    assert_eq!(fs::read(external.join(relative)).unwrap(), b"baseline");
    assert_eq!(doc.text, "baseline");
}

#[test]
fn refuses_a_leaf_replaced_with_a_file_symlink() {
    let (tmp, project, relative) = fixture(b"baseline");
    let external = tmp.path().join("external.txt");
    let path = project.root.join(&relative);
    fs::write(&external, b"baseline").unwrap();
    let mut doc = project.open_text(&relative).unwrap();
    fs::remove_file(&path).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&external, &path).unwrap();
    #[cfg(windows)]
    match std::os::windows::fs::symlink_file(&external, &path) {
        Err(e) if e.raw_os_error() == Some(1314) => return,
        result => result.unwrap(),
    }
    assert!(project.open_text(&relative).is_err());
    assert!(project.save_text(&mut doc, "wrong").is_err());
    assert_eq!(fs::read(external).unwrap(), b"baseline");
}

#[cfg(windows)]
#[test]
fn keeps_file_streams_and_refuses_a_competing_writer() {
    let (_tmp, project, relative) = fixture(b"original");
    let path = project.root.join(&relative);
    let mut stream = path.as_os_str().to_owned();
    stream.push(":annotation");
    fs::write(&stream, "metadata").unwrap();
    let mut doc = project.open_text(&relative).unwrap();
    let writer = OpenOptions::new().write(true).open(&path).unwrap();
    assert!(project.save_text(&mut doc, "replacement").is_err());
    assert_eq!(fs::read(&path).unwrap(), b"original");
    drop(writer);
    project.save_text(&mut doc, "replacement").unwrap();
    assert_eq!(fs::read(stream).unwrap(), b"metadata");
}

#[cfg(windows)]
#[test]
fn honors_explicit_dacl_and_preserves_it_on_success() {
    fn icacls(path: &Path, args: &[&str]) -> Vec<u8> {
        let output = std::process::Command::new("icacls")
            .arg(path)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        output.stdout
    }
    let (_tmp, project, relative) = fixture(b"original");
    let path = project.root.join(&relative);
    let mut doc = project.open_text(&relative).unwrap();
    // Everyone, Write Data. A temp-file replacement would bypass this deny ACE.
    icacls(&path, &["/deny", "*S-1-1-0:(WD)"]);
    let denied = icacls(&path, &[]);
    assert_eq!(
        project.save_text(&mut doc, "edit").unwrap_err().kind(),
        ErrorKind::PermissionDenied
    );
    assert_eq!(fs::read(&path).unwrap(), b"original");
    assert_eq!(doc.text, "original");
    assert_eq!(icacls(&path, &[]), denied);
    icacls(&path, &["/remove:d", "*S-1-1-0"]);
    icacls(&path, &["/grant", "*S-1-1-0:(R)"]);
    let allowed = icacls(&path, &[]);
    project.save_text(&mut doc, "edit").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"edit");
    assert_eq!(icacls(&path, &[]), allowed);
}

#[cfg(unix)]
#[test]
fn keeps_posix_permissions_and_rejects_non_regular_files() {
    use std::os::unix::{fs::PermissionsExt, net::UnixListener};
    let (_tmp, project, relative) = fixture(b"x");
    let path = project.root.join(&relative);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    let mut doc = project.open_text(&relative).unwrap();
    project.save_text(&mut doc, "y").unwrap();
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o7777,
        0o640
    );
    fs::set_permissions(&path, fs::Permissions::from_mode(0o4640)).unwrap();
    assert!(project.save_text(&mut doc, "z").is_err());
    assert_eq!(fs::read(&path).unwrap(), b"y");
    let _socket = UnixListener::bind(project.root.join("socket")).unwrap();
    assert!(project.open_text(Path::new("socket")).is_err());
}
