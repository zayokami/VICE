use std::{fs, io::ErrorKind, path::Path};
use tempfile::tempdir;
use vice_core::Project;

#[test]
fn renames_entries_and_allows_case_only_changes() {
    let home = tempdir().unwrap();
    let project = Project::create(&home.path().join("demo")).unwrap();
    fs::create_dir(project.root.join("assets")).unwrap();
    fs::write(project.root.join("assets/old.txt"), b"x").unwrap();
    let renamed = project
        .rename_entry(Path::new("assets/old.txt"), "new.txt")
        .unwrap();
    assert_eq!(renamed, Path::new("assets/new.txt"));
    assert_eq!(fs::read(project.root.join("assets/new.txt")).unwrap(), b"x");
    assert!(!project.root.join("assets/old.txt").exists());

    let cased = project.rename_entry(&renamed, "New.txt").unwrap();
    assert_eq!(cased, Path::new("assets/New.txt"));
    assert_eq!(fs::read(project.root.join("assets/New.txt")).unwrap(), b"x");

    fs::write(project.root.join("assets/other.txt"), b"y").unwrap();
    assert_eq!(
        project
            .rename_entry(&cased, "other.txt")
            .unwrap_err()
            .kind(),
        ErrorKind::AlreadyExists
    );
    assert_eq!(
        fs::read(project.root.join("assets/other.txt")).unwrap(),
        b"y"
    );
    assert_eq!(fs::read(project.root.join("assets/New.txt")).unwrap(), b"x");
}

#[test]
fn creates_folders_and_refuses_invalid_or_existing_names() {
    let home = tempdir().unwrap();
    let project = Project::create(&home.path().join("demo")).unwrap();
    let created = project.create_folder(Path::new(""), "assets").unwrap();
    assert_eq!(created, Path::new("assets"));
    let nested = project
        .create_folder(Path::new("assets"), "stream")
        .unwrap();
    assert_eq!(nested, Path::new("assets/stream"));
    assert!(project.root.join("assets/stream").is_dir());
    assert_eq!(
        project
            .create_folder(Path::new(""), "assets")
            .unwrap_err()
            .kind(),
        ErrorKind::AlreadyExists
    );
    assert_eq!(
        project
            .create_folder(Path::new("assets"), "stream")
            .unwrap_err()
            .kind(),
        ErrorKind::AlreadyExists
    );
    for name in ["", ".", "..", "a/b", "a\\b"] {
        assert_eq!(
            project
                .create_folder(Path::new("assets"), name)
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidInput,
            "{name:?}"
        );
    }
    #[cfg(windows)]
    for name in ["CON", "name.", "name ", "a:b"] {
        assert_eq!(
            project
                .create_folder(Path::new("assets"), name)
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidInput,
            "{name:?}"
        );
    }
    assert_eq!(
        project
            .create_folder(Path::new("../x"), "ok")
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
}

#[test]
fn entry_paths_are_confined_to_the_project() {
    let home = tempdir().unwrap();
    let project = Project::create(&home.path().join("demo")).unwrap();
    fs::write(project.root.join("file.txt"), b"x").unwrap();
    assert_eq!(
        project.entry_path(Path::new("file.txt")).unwrap(),
        project.root.join("file.txt")
    );
    for relative in ["", "../file.txt", "/file.txt", "folder/../file.txt"] {
        assert_eq!(
            project.entry_path(Path::new(relative)).unwrap_err().kind(),
            ErrorKind::InvalidInput,
            "{relative:?}"
        );
    }
    assert_eq!(
        project
            .entry_path(Path::new("missing.txt"))
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );
    assert_eq!(
        project.rename_entry(Path::new(""), "x").unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
}

#[test]
fn links_cannot_be_renamed_or_used_as_parents() {
    let home = tempdir().unwrap();
    let project = Project::create(&home.path().join("demo")).unwrap();
    let outside = home.path().join("outside");
    fs::create_dir(&outside).unwrap();
    link_dir(&outside, &project.root.join("linked"));
    assert_eq!(
        project
            .rename_entry(Path::new("linked"), "renamed")
            .unwrap_err()
            .to_string(),
        "Links cannot be renamed, deleted, or created through here."
    );
    assert_eq!(
        project
            .create_folder(Path::new("linked"), "child")
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
    assert!(!outside.join("child").exists());
}

#[test]
fn extraction_directories_refuse_links_in_any_component() {
    let home = tempdir().unwrap();
    let project = Project::create(&home.path().join("demo")).unwrap();
    let created = project.ensure_directory(Path::new("a/b")).unwrap();
    assert!(created.is_dir());
    let outside = home.path().join("outside");
    fs::create_dir(&outside).unwrap();
    link_dir(&outside, &project.root.join("a").join("linked"));
    assert!(
        project
            .ensure_directory(Path::new("a/linked/deeper"))
            .is_err()
    );
    assert!(!outside.join("deeper").exists());
}

#[test]
fn a_project_root_replaced_by_a_link_cannot_rename_or_delete_children() {
    let home = tempdir().unwrap();
    let project = Project::create(&home.path().join("demo")).unwrap();
    fs::write(project.root.join("file.txt"), b"x").unwrap();
    let linked = home.path().join("linked-project");
    link_dir(&project.root, &linked);
    let manifest = project
        .manifest_path
        .file_name()
        .expect("the manifest file name");
    let through_link = Project::open(&linked.join(manifest)).unwrap();
    assert_eq!(
        through_link
            .rename_entry(Path::new("file.txt"), "renamed.txt")
            .unwrap_err()
            .to_string(),
        "Links cannot be renamed, deleted, or created through here."
    );
    assert!(project.root.join("file.txt").is_file());
}

#[cfg(windows)]
fn link_dir(target: &Path, link: &Path) {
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
