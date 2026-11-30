use std::{fs, path::Path};
use tempfile::tempdir;
use vice_core::{EntryKind, MANIFEST, Preferences, Project, Recent, SettingsStore};

#[test]
fn moved_project_reopens_without_rewriting_its_manifest() {
    let home = tempdir().unwrap();
    let original = home.path().join("灯光");
    let project = Project::create(&original).unwrap();
    let bytes = fs::read(original.join(MANIFEST)).unwrap();
    let moved = home.path().join("moved");
    fs::rename(original, &moved).unwrap();
    let reopened = Project::open(&moved.join(MANIFEST)).unwrap();
    assert_eq!((project.id, project.name), (reopened.id, reopened.name));
    assert_eq!(reopened.root, moved);
    assert_eq!(fs::read(moved.join(MANIFEST)).unwrap(), bytes);
}

#[test]
fn create_never_adopts_an_existing_directory() {
    let home = tempdir().unwrap();
    let original = home.path().join(MANIFEST);
    fs::write(&original, "original").unwrap();
    assert!(Project::create(home.path()).is_err());
    assert_eq!(fs::read_to_string(original).unwrap(), "original");
}

#[test]
fn explorer_lists_real_children_and_rejects_parent_paths() {
    let home = tempdir().unwrap();
    let project = Project::create(&home.path().join("demo")).unwrap();
    fs::create_dir(project.root.join("assets")).unwrap();
    fs::write(project.root.join("assets/test.txt"), "hi").unwrap();
    assert_eq!(
        project.entries(Path::new("")).unwrap()[0].kind,
        EntryKind::Directory
    );
    assert_eq!(
        project.entries(Path::new("assets")).unwrap()[0].relative,
        Path::new("assets/test.txt")
    );
    assert!(project.entries(Path::new("assets/../..")).is_err());
}

#[test]
fn entries_report_file_sizes_and_filesystem_modification_times() {
    use std::time::{Duration, SystemTime};

    let home = tempdir().unwrap();
    let project = Project::create(&home.path().join("demo")).unwrap();
    let assets = project.root.join("assets");
    fs::create_dir_all(assets.join("models")).unwrap();
    fs::write(assets.join("empty.bin"), []).unwrap();
    let contents = "灯光\n";
    let file = assets.join("scene.txt");
    fs::write(&file, contents).unwrap();
    fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000))
        .unwrap();

    let entries = project.entries(Path::new("assets")).unwrap();
    for (path, kind, bytes) in [
        (
            "assets/scene.txt",
            EntryKind::File,
            Some(contents.len() as u64),
        ),
        ("assets/empty.bin", EntryKind::File, Some(0)),
        ("assets/models", EntryKind::Directory, None),
    ] {
        let entry = entries
            .iter()
            .find(|e| e.relative == Path::new(path))
            .unwrap();
        let modified = fs::metadata(project.root.join(path))
            .unwrap()
            .modified()
            .unwrap();
        assert_eq!(entry.kind, kind, "{path}");
        assert_eq!(entry.bytes, bytes, "{path}");
        assert_eq!(entry.modified, Some(modified), "{path}");
        assert_eq!(entry.metadata_error, None, "{path}");
    }
}

#[test]
fn listing_distinguishes_an_empty_directory_from_a_missing_one() {
    let home = tempdir().unwrap();
    let project = Project::create(&home.path().join("demo")).unwrap();
    let folder = Path::new("assets");
    fs::create_dir(project.root.join(folder)).unwrap();
    assert!(project.entries(folder).unwrap().is_empty());
    fs::remove_dir(project.root.join(folder)).unwrap();
    assert_eq!(
        project.entries(folder).unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );
}

#[test]
fn legacy_preferences_default_only_the_missing_inspector_width() {
    let home = tempdir().unwrap();
    let store = SettingsStore(home.path().to_owned());
    fs::write(
        home.path().join("settings.json"),
        r#"{"version":1,"data":{"dark":false,"compact":true,"explorerWidth":330,"defaultDirectory":"projects"}}"#,
    )
    .unwrap();

    let mut prefs = store.preferences().unwrap();
    assert_eq!(
        prefs.inspector_width,
        Preferences::default().inspector_width
    );
    assert!(!prefs.dark);
    assert!(prefs.compact);
    assert_eq!(prefs.explorer_width, 330.);
    assert_eq!(
        prefs.default_directory.as_deref(),
        Some(Path::new("projects"))
    );

    prefs.inspector_width = 350.;
    store.save_preferences(&prefs).unwrap();
    assert_eq!(store.preferences().unwrap().inspector_width, 350.);
}

#[test]
fn preferences_and_history_survive_a_fresh_session() {
    let home = tempdir().unwrap();
    let project = Project::create(&home.path().join("demo")).unwrap();
    let store = SettingsStore(home.path().join("settings"));
    let settings = Preferences {
        dark: false,
        compact: true,
        explorer_width: 310.,
        ..Default::default()
    };
    store.save_preferences(&Preferences::default()).unwrap();
    store.save_preferences(&settings).unwrap();
    let mut history = Vec::new();
    Recent::record(&mut history, &project, true);
    Recent::record(&mut history, &project, false);
    store.save_history(&history).unwrap();
    let reopened = SettingsStore(store.0);
    assert_eq!(reopened.preferences().unwrap().explorer_width, 310.);
    assert!(!reopened.preferences().unwrap().dark);
    let history = reopened.history().unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(Project::open(&history[0].path).unwrap().id, project.id);
}

#[test]
fn unsupported_manifests_and_corrupt_preferences_are_preserved() {
    let home = tempdir().unwrap();
    let project = Project::create(&home.path().join("demo")).unwrap();
    let path = project.root.join(MANIFEST);
    let mut json: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    json["schemaVersion"] = 999.into();
    fs::write(&path, json.to_string()).unwrap();
    assert!(Project::open(&path).is_err());
    let store = SettingsStore(home.path().to_owned());
    fs::write(store.0.join("settings.json"), "broken").unwrap();
    assert!(store.preferences().is_err());
    assert_eq!(
        fs::read_to_string(store.0.join("settings.json")).unwrap(),
        "broken"
    );
}
