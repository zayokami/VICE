use std::{
    fs::{self, OpenOptions},
    io::{self, ErrorKind},
    path::{Path, PathBuf},
};
use tempfile::{TempDir, tempdir};
use vice_core::{MANIFEST, Project};

fn fixture(bytes: &[u8]) -> (TempDir, Project, PathBuf) {
    let tmp = tempdir().unwrap();
    // Some Unix temp directories have a symlink in their absolute path.
    let parent = tmp.path();
    #[cfg(unix)]
    let parent = parent.canonicalize().unwrap();
    let project = Project::create(&parent.join("Café Project")).unwrap();
    let relative = PathBuf::from("café/résumé.txt");
    let path = project.root.join(&relative);
    fs::create_dir(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
    (tmp, project, relative)
}

#[track_caller]
fn assert_error(error: io::Error, kind: ErrorKind, cause: &str) {
    assert_eq!(error.kind(), kind, "{error}");
    assert!(
        error.to_string().contains(cause),
        "expected {cause:?} in {error:?}"
    );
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
fn reports_line_endings_and_bom_and_allows_tabs() {
    for (bytes, crlf, bom) in [
        (b"a\tb\n".as_slice(), false, false),
        (b"\xef\xbb\xbfa\tb\r\n".as_slice(), true, true),
    ] {
        let (_tmp, project, relative) = fixture(bytes);
        let document = project.open_text(&relative).unwrap();
        assert_eq!(document.text, "a\tb\n");
        assert_eq!(document.crlf(), crlf);
        assert_eq!(document.has_bom(), bom);
    }
}

#[test]
fn set_crlf_controls_the_next_save() {
    let (_tmp, project, relative) = fixture(b"alpha\r\nbeta\r\n");
    let path = project.root.join(&relative);
    let mut document = project.open_text(&relative).unwrap();
    assert!(document.crlf());
    assert_eq!(document.text, "alpha\nbeta\n");
    document.set_crlf(false);
    project.save_text(&mut document, "alpha\nbeta\n").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"alpha\nbeta\n");
    assert!(!document.crlf());
    document.set_crlf(true);
    project.save_text(&mut document, "gamma\n").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"gamma\r\n");
    assert!(document.crlf());
}

#[test]
fn refuses_leading_fe_ff_when_the_file_has_no_bom() {
    let (_tmp, project, relative) = fixture(b"plain");
    let path = project.root.join(&relative);
    let mut document = project.open_text(&relative).unwrap();
    assert!(!document.has_bom());
    assert_error(
        project
            .save_text(&mut document, "\u{feff}plain")
            .unwrap_err(),
        ErrorKind::InvalidData,
        "leading U+FEFF",
    );
    assert_eq!(fs::read(&path).unwrap(), b"plain");
    assert_eq!(document.text, "plain");
}

#[test]
fn the_editor_limit_is_exclusive_above_exactly_one_mib() {
    const LIMIT: usize = 1024 * 1024;
    let (_tmp, project, relative) = fixture(b"plain");
    let path = project.root.join(&relative);
    let mut document = project.open_text(&relative).unwrap();
    let exact = "a".repeat(LIMIT);
    project.save_text(&mut document, &exact).unwrap();
    assert_eq!(fs::metadata(&path).unwrap().len(), LIMIT as u64);
    // Length alone decides the limit: invalid content beyond it reports the
    // size error rather than a narrower parse error.
    let over_limit_with_lone_cr = "a".repeat(LIMIT) + "\r";
    assert_error(
        project
            .save_text(&mut document, &over_limit_with_lone_cr)
            .unwrap_err(),
        ErrorKind::InvalidData,
        "1 MiB",
    );
    assert_eq!(fs::metadata(&path).unwrap().len(), LIMIT as u64);
    assert_eq!(document.text, exact);
}

#[test]
fn authored_errors_expose_a_stable_problem_code() {
    let (_tmp, project, relative) = fixture(b"plain");
    let mut document = project.open_text(&relative).unwrap();
    let error = project.save_text(&mut document, "x\0").unwrap_err();
    let problem = vice_core::Problem::of(&error).expect("VICE-authored error");
    assert_eq!(problem.code, "core.control_bytes");
    assert!(problem.args.is_empty());
    assert_eq!(error.to_string(), "The file contains binary control bytes.");
    let missing = project.open_text(Path::new("missing.txt")).unwrap_err();
    assert!(vice_core::Problem::of(&missing).is_none());
}

#[test]
fn rejects_binary_invalid_utf8_and_ambiguous_line_endings() {
    let (_tmp, project, relative) = fixture(b"");
    let path = project.root.join(&relative);
    for (bytes, cause) in [
        (b"x\0y".as_slice(), "binary control"),
        (b"\xef\xbb\xbf\xff", "not valid UTF-8"),
        (b"x\x1by", "binary control"),
        (b"one\rtwo", "lone CR"),
        (b"\r\n\n", "mixed LF and CRLF"),
    ] {
        fs::write(&path, bytes).unwrap();
        assert_error(
            project.open_text(&relative).unwrap_err(),
            ErrorKind::InvalidData,
            cause,
        );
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
    let bytes = format!("\u{feff}{}\r\n", "a".repeat(LIMIT - 5)).into_bytes();
    assert_eq!(bytes.len(), LIMIT);
    assert_eq!(fs::read(&path).unwrap(), bytes);
    assert_eq!(doc.text, exact);
    assert_eq!(project.open_text(&relative).unwrap().text, exact);
    let over_limit = exact.clone() + "x";
    for (bad_edit, cause) in [
        (over_limit.as_str(), "1 MiB"),
        ("x\0", "binary control"),
        ("x\r", "lone CR"),
        ("one\r\ntwo\n", "mixed LF and CRLF"),
    ] {
        assert_error(
            project.save_text(&mut doc, bad_edit).unwrap_err(),
            ErrorKind::InvalidData,
            cause,
        );
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(doc.text, exact);
    }
    let mut oversized = bytes.clone();
    oversized.push(b'x');
    fs::write(&path, &oversized).unwrap();
    assert_error(
        project.open_text(&relative).unwrap_err(),
        ErrorKind::InvalidData,
        "1 MiB",
    );
    assert_error(
        project.save_text(&mut doc, "short").unwrap_err(),
        ErrorKind::InvalidData,
        "1 MiB",
    );
    assert_eq!(fs::read(&path).unwrap(), oversized);
    assert_eq!(doc.text, exact);
    fs::write(&path, bytes).unwrap();
    project.save_text(&mut doc, "short\n").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"\xef\xbb\xbfshort\r\n");
    assert_eq!(doc.text, "short\n");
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
    assert_error(
        project.save_text(&mut doc, "edit").unwrap_err(),
        ErrorKind::Other,
        "changed on disk",
    );
    assert_eq!(doc.text, "unsaved buffer");
    assert_eq!(fs::read(&path).unwrap(), b"change");
    fs::remove_file(&path).unwrap();
    assert_error(
        project.save_text(&mut doc, "edit").unwrap_err(),
        ErrorKind::NotFound,
        "deleted or moved",
    );
    assert_eq!(
        fs::symlink_metadata(&path).unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert_eq!(doc.text, "unsaved buffer");
    fs::write(&path, b"before").unwrap();
    project.save_text(&mut doc, "retry").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"retry");
    assert_eq!(doc.text, "retry");
}

#[test]
fn refuses_format_only_conflicts_and_stale_second_editor() {
    let (_tmp, project, relative) = fixture(b"x\r\n");
    let path = project.root.join(&relative);
    let mut doc = project.open_text(&relative).unwrap();
    doc.text = "unsaved buffer".into();
    for external in [b"x\n".as_slice(), b"\xef\xbb\xbfx\r\n"] {
        fs::write(&path, external).unwrap();
        assert_error(
            project.save_text(&mut doc, "x\n").unwrap_err(),
            ErrorKind::Other,
            "changed on disk",
        );
        assert_eq!(fs::read(&path).unwrap(), external);
        assert_eq!(doc.text, "unsaved buffer");
    }
    let mut first = project.open_text(&relative).unwrap();
    let mut second = project.open_text(&relative).unwrap();
    second.text = "second draft".into();
    project.save_text(&mut first, "first\n").unwrap();
    assert_error(
        project.save_text(&mut second, "second").unwrap_err(),
        ErrorKind::Other,
        "changed on disk",
    );
    assert_eq!(first.text, "first\n");
    assert_eq!(second.text, "second draft");
    assert_eq!(fs::read(&path).unwrap(), b"\xef\xbb\xbffirst\r\n");
    assert_eq!(project.open_text(&relative).unwrap().text, "first\n");
}

#[test]
fn paths_and_project_identity_cannot_retarget_a_buffer() {
    let (tmp, project, relative) = fixture(b"source");
    let path = project.root.join(&relative);
    for invalid in [
        Path::new(""),
        Path::new("../else"),
        Path::new("café/../café/résumé.txt"),
        tmp.path(),
    ] {
        assert_error(
            project.open_text(invalid).unwrap_err(),
            ErrorKind::InvalidInput,
            "relative to the project",
        );
    }
    let directory_error = project.open_text(Path::new("café")).unwrap_err();
    #[cfg(unix)]
    assert_error(directory_error, ErrorKind::InvalidData, "regular files");
    #[cfg(windows)]
    assert_eq!(directory_error.kind(), ErrorKind::PermissionDenied);
    #[cfg(windows)]
    assert_eq!(
        directory_error.raw_os_error(),
        Some(windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED as i32)
    );

    let mut doc = project.open_text(&relative).unwrap();
    doc.text = "unsaved buffer".into();
    let copied_root = tmp.path().join("copy");
    fs::create_dir_all(copied_root.join("café")).unwrap();
    fs::copy(project.root.join(MANIFEST), copied_root.join(MANIFEST)).unwrap();
    fs::write(copied_root.join(&relative), "source").unwrap();
    let copy = Project::open(&copied_root.join(MANIFEST)).unwrap();
    assert_eq!(copy.id, project.id);
    assert_error(
        copy.save_text(&mut doc, "bad").unwrap_err(),
        ErrorKind::InvalidInput,
        "project or relative path",
    );
    assert_eq!(fs::read(&path).unwrap(), b"source");
    assert_eq!(fs::read(copied_root.join(&relative)).unwrap(), b"source");
    assert_eq!(doc.relative, relative);
    assert_eq!(doc.text, "unsaved buffer");

    let other = Path::new("other.txt");
    let other_path = project.root.join(other);
    fs::write(&other_path, b"source").unwrap();
    doc.relative = other.into();
    assert_error(
        project.save_text(&mut doc, "bad").unwrap_err(),
        ErrorKind::InvalidInput,
        "project or relative path",
    );
    assert_eq!(fs::read(&path).unwrap(), b"source");
    assert_eq!(fs::read(&other_path).unwrap(), b"source");
    assert_eq!(doc.relative, other);
    assert_eq!(doc.text, "unsaved buffer");

    doc.relative = relative.clone();
    project.save_text(&mut doc, "retry").unwrap();
    assert_eq!(fs::read(path).unwrap(), b"retry");
    assert_eq!(doc.text, "retry");
    assert_eq!(fs::read(other_path).unwrap(), b"source");
    assert_eq!(fs::read(copied_root.join(relative)).unwrap(), b"source");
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
    let readonly_error = project.save_text(&mut doc, "bad").unwrap_err();
    #[cfg(unix)]
    assert_error(readonly_error, ErrorKind::PermissionDenied, "read-only");
    #[cfg(windows)]
    assert_eq!(readonly_error.kind(), ErrorKind::PermissionDenied);
    #[cfg(windows)]
    assert_eq!(
        readonly_error.raw_os_error(),
        Some(windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED as i32)
    );
    assert!(fs::metadata(&path).unwrap().permissions().readonly());
    assert_eq!(fs::read(&path).unwrap(), b"original");
    assert_eq!(doc.text, "original");
    fs::set_permissions(&path, permissions).unwrap();
    let external = tmp.path().join("external");
    fs::hard_link(&path, &external).unwrap();
    assert_error(
        project.save_text(&mut doc, "bad").unwrap_err(),
        ErrorKind::InvalidData,
        "multiple hard links",
    );
    assert_eq!(fs::read(&path).unwrap(), b"original");
    assert_eq!(fs::read(&external).unwrap(), b"original");
    assert_eq!(doc.text, "original");
    fs::remove_file(external).unwrap();
    project.save_text(&mut doc, "retry").unwrap();
    assert_eq!(fs::read(path).unwrap(), b"retry");
    assert_eq!(doc.text, "retry");
}

#[cfg(windows)]
#[test]
fn dos_aliases_streams_and_parent_aliases_are_rejected() {
    let (_tmp, project, relative) = fixture(b"origin");
    for path in [
        "café/CON.txt",
        "café/COM¹",
        "café/résumé.txt::$DATA",
        "café/résumé.txt.",
        "café/.. /vice.project.json",
    ] {
        assert_error(
            project.open_text(Path::new(path)).unwrap_err(),
            ErrorKind::InvalidInput,
            "Device names, aliases, and alternate data streams",
        );
    }
    assert_error(
        project.open_text(Path::new("C:relative")).unwrap_err(),
        ErrorKind::InvalidInput,
        "relative to the project",
    );
    assert_eq!(fs::read(project.root.join(relative)).unwrap(), b"origin");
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
    let _reader = fs::File::open(&path).unwrap();
    let mut doc = project.open_text(&relative).unwrap();
    project.save_text(&mut doc, "after").unwrap();
    assert_eq!(fs::read(path).unwrap(), b"after");
    assert_eq!(doc.text, "after");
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
    assert_directory_link_error(project.asset_sha256(&relative, || false).unwrap_err());
    assert_directory_link_error(project.open_text(&relative).unwrap_err());
    assert_directory_link_error(project.save_text(&mut doc, "wrong").unwrap_err());
    assert_eq!(fs::read(external.join(&relative)).unwrap(), b"baseline");
    assert_eq!(doc.text, "baseline");
    fs::rename(&project.root, tmp.path().join("moved")).unwrap();
    link_dir(&external, &project.root);
    assert_directory_link_error(project.asset_sha256(&relative, || false).unwrap_err());
    assert_directory_link_error(project.open_text(&relative).unwrap_err());
    assert_directory_link_error(project.save_text(&mut doc, "wrong").unwrap_err());
    assert_eq!(fs::read(external.join(&relative)).unwrap(), b"baseline");
    assert_eq!(doc.text, "baseline");
}

fn assert_directory_link_error(error: io::Error) {
    // O_DIRECTORY | O_NOFOLLOW can report ENOTDIR for an intermediate symlink.
    #[cfg(unix)]
    if error.raw_os_error() == Some(rustix::io::Errno::NOTDIR.raw_os_error()) {
        return;
    }
    assert_link_error(error);
}

#[cfg(unix)]
fn assert_link_error(error: io::Error) {
    assert_eq!(
        error.raw_os_error(),
        Some(rustix::io::Errno::LOOP.raw_os_error()),
        "{error}"
    );
}

#[cfg(windows)]
fn assert_link_error(error: io::Error) {
    assert_error(error, ErrorKind::InvalidData, "link or reparse point");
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
        Err(error)
            if error.raw_os_error()
                == Some(windows_sys::Win32::Foundation::ERROR_PRIVILEGE_NOT_HELD as i32) =>
        {
            panic!(
                "Windows file-symlink test requires Developer Mode or SeCreateSymbolicLinkPrivilege. Enable Developer Mode or grant that privilege to this test account, then rerun the test. {error}"
            )
        }
        Err(error) => panic!("creating the Windows file symlink failed: {error}"),
        result => result.unwrap(),
    }
    assert_link_error(project.asset_sha256(&relative, || false).unwrap_err());
    assert_link_error(project.open_text(&relative).unwrap_err());
    assert_link_error(project.save_text(&mut doc, "wrong").unwrap_err());
    assert_eq!(fs::read(external).unwrap(), b"baseline");
    assert!(
        fs::symlink_metadata(&path)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(doc.text, "baseline");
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
    assert_eq!(
        project
            .asset_sha256(&relative, || false)
            .unwrap_err()
            .raw_os_error(),
        Some(windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION as i32)
    );
    let error = project.save_text(&mut doc, "replacement").unwrap_err();
    assert_eq!(
        error.raw_os_error(),
        Some(windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION as i32)
    );
    assert_eq!(fs::read(&path).unwrap(), b"original");
    assert_eq!(doc.text, "original");
    drop(writer);
    project.save_text(&mut doc, "replacement").unwrap();
    assert_eq!(fs::read(stream).unwrap(), b"metadata");
    assert_eq!(doc.text, "replacement");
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
    let denied_error = project.save_text(&mut doc, "edit").unwrap_err();
    assert_eq!(denied_error.kind(), ErrorKind::PermissionDenied);
    assert_eq!(
        denied_error.raw_os_error(),
        Some(windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED as i32)
    );
    assert_eq!(fs::read(&path).unwrap(), b"original");
    assert_eq!(doc.text, "original");
    assert_eq!(icacls(&path, &[]), denied);
    icacls(&path, &["/remove:d", "*S-1-1-0"]);
    icacls(&path, &["/grant", "*S-1-1-0:(R)"]);
    let allowed = icacls(&path, &[]);
    project.save_text(&mut doc, "edit").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"edit");
    assert_eq!(doc.text, "edit");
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
    assert_error(
        project.save_text(&mut doc, "z").unwrap_err(),
        ErrorKind::InvalidData,
        "special permission bits",
    );
    assert_eq!(fs::read(&path).unwrap(), b"y");
    assert_eq!(doc.text, "y");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    project.save_text(&mut doc, "z").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"z");
    assert_eq!(doc.text, "z");
    let _socket = UnixListener::bind(project.root.join("socket")).unwrap();
    let socket_error = project.open_text(Path::new("socket")).unwrap_err();
    assert_eq!(socket_error.kind(), ErrorKind::Other);
    assert_eq!(
        socket_error.raw_os_error(),
        Some(rustix::io::Errno::NXIO.raw_os_error())
    );
}
