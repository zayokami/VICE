use std::{fs, io::ErrorKind, path::Path};
use tempfile::tempdir;
use vice_core::{
    EntryKind, Game, MANIFEST, Preferences, Project, Recent, SettingsStore, VicepfView,
};

const LEGACY: &str = "vice.project.json";
const LEGACY_JSON: &[u8] = br#"{ "schemaVersion": 1, "projectId": "00112233-4455-6677-8899-aabbccddeeff", "name": "Old project" }
"#;

#[test]
fn moved_project_reopens_its_renamed_manifest_without_rewriting_it() {
    let home = tempdir().unwrap();
    let original = home.path().join("résumé");
    let project = Project::create_for_game(&original, Game::GtaVi).unwrap();
    assert_eq!(MANIFEST, "project.VICEPF");
    assert_eq!(project.manifest_path, original.join(MANIFEST));
    let bytes = fs::read(&project.manifest_path).unwrap();
    let mut expected = b"VICEPF\x01\x01".to_vec();
    expected.extend_from_slice(project.id.as_bytes());
    expected.extend_from_slice(&[8, 0]); // UTF-8 byte length of "résumé".
    expected.extend_from_slice("résumé".as_bytes());
    assert_eq!(bytes, expected);
    let moved = home.path().join("moved");
    fs::rename(original, &moved).unwrap();
    let renamed = moved.join("my project.vIcEpF");
    fs::rename(moved.join(MANIFEST), &renamed).unwrap();
    let reopened = Project::open(&renamed).unwrap();
    assert_eq!(reopened.id, project.id);
    assert_eq!(reopened.name, project.name);
    assert_eq!(reopened.game, Game::GtaVi);
    assert_eq!(reopened.root, moved);
    assert_eq!(reopened.manifest_path, renamed);
    let mut history = Vec::new();
    Recent::record(&mut history, &project, true);
    Recent::record(&mut history, &reopened, false);
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].path, renamed);
    assert_eq!(Project::open(&history[0].path).unwrap().game, Game::GtaVi);
    assert_eq!(fs::read(renamed).unwrap(), bytes);
}

#[test]
fn vicepf_view_borrows_uuid_and_utf8_name_even_from_an_unaligned_slice() {
    let dir = tempdir().unwrap();
    let project = Project::create_for_game(&dir.path().join("café"), Game::GtaVi).unwrap();
    let mut buffer = vec![0];
    buffer.extend(fs::read(&project.manifest_path).unwrap());
    let record = &buffer[1..];
    let view = VicepfView::parse(record).unwrap();
    assert_eq!(view.id, &project.id);
    assert_eq!(view.id.as_bytes().as_ptr(), record[8..].as_ptr());
    assert_eq!(view.name, "café");
    assert_eq!(view.name.as_ptr(), record[26..].as_ptr());
    assert_eq!(view.game, Game::GtaVi);
}

#[cfg(windows)]
#[test]
fn mapped_vicepf_denies_writers_only_while_the_view_is_in_use() {
    use std::fs::OpenOptions;
    use vice_core::with_vicepf;
    use windows_sys::Win32::{
        Foundation::ERROR_SHARING_VIOLATION,
        System::Memory::{MEM_MAPPED, MEMORY_BASIC_INFORMATION, PAGE_READONLY, VirtualQuery},
    };

    let dir = tempdir().unwrap();
    let project = Project::create(&dir.path().join("harbor")).unwrap();
    let path = &project.manifest_path;
    let open_writer = || OpenOptions::new().write(true).open(path);
    with_vicepf(path, |view| {
        let mut region = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: The address belongs to the live view and region is a valid output buffer.
        let written = unsafe {
            VirtualQuery(
                view.name.as_ptr().cast(),
                &mut region,
                size_of::<MEMORY_BASIC_INFORMATION>(),
            )
        };
        assert_eq!(written, size_of::<MEMORY_BASIC_INFORMATION>());
        assert_eq!(region.Type, MEM_MAPPED);
        assert_eq!(region.Protect, PAGE_READONLY);
        assert_eq!(view.name, "harbor");
        assert_eq!(view.id, &project.id);
        assert_eq!(
            open_writer().unwrap_err().raw_os_error(),
            Some(ERROR_SHARING_VIOLATION as i32)
        );
        assert_eq!(Project::open(path).unwrap().id, project.id);
    })
    .unwrap();
    let writer = open_writer().unwrap();
    assert_eq!(
        Project::open(path).unwrap_err().raw_os_error(),
        Some(ERROR_SHARING_VIOLATION as i32)
    );
    drop(writer);
    assert_eq!(Project::open(path).unwrap().id, project.id);
}

#[test]
fn default_projects_use_generic_and_both_games_have_display_labels() {
    assert_eq!(Game::Generic.label(), "Other Game");
    assert_eq!(Game::GtaVi.label(), "Grand Theft Auto VI");
    let home = tempdir().unwrap();
    let project = Project::create(&home.path().join("default")).unwrap();
    assert_eq!(project.game, Game::Generic);
    assert_eq!(
        Project::open(&project.manifest_path).unwrap().game,
        Game::Generic
    );
    assert!(!project.root.join(LEGACY).exists());
}

#[test]
fn opens_and_records_the_exact_legacy_manifest_without_migration() {
    let home = tempdir().unwrap();
    let path = home.path().join(LEGACY);
    fs::write(&path, LEGACY_JSON).unwrap();
    let project = Project::open(&path).unwrap();
    assert_eq!(
        project.id.to_string(),
        "00112233-4455-6677-8899-aabbccddeeff"
    );
    assert_eq!(project.name, "Old project");
    assert_eq!(project.game, Game::Generic);
    assert_eq!(project.root, home.path());
    assert_eq!(project.manifest_path, path);
    let mut history = Vec::new();
    Recent::record(&mut history, &project, false);
    let store = SettingsStore(home.path().join("prefs"));
    store.save_history(&history).unwrap();
    let recent = store.history().unwrap().remove(0);
    assert_eq!(recent.path, path);
    assert_eq!(Project::open(&recent.path).unwrap().id, project.id);
    assert_eq!(fs::read(&path).unwrap(), LEGACY_JSON);
    assert!(!home.path().join(MANIFEST).exists());
    for other in ["Vice.Project.json", "other.json"] {
        let other = home.path().join(other);
        assert_eq!(
            Project::open(&other).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
    }
    let disguised = home.path().join("other.vicepf");
    fs::write(&disguised, LEGACY_JSON).unwrap();
    assert_eq!(
        Project::open(&disguised).unwrap_err().kind(),
        ErrorKind::InvalidData
    );
}

#[test]
fn rejects_corrupt_or_unsupported_binary_records_without_rewriting() {
    let home = tempdir().unwrap();
    let project = Project::create(&home.path().join("demo")).unwrap();
    let path = project.manifest_path;
    let valid = fs::read(&path).unwrap();
    let reject = |bytes: &[u8]| {
        fs::write(&path, bytes).unwrap();
        assert_eq!(
            Project::open(&path).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
        assert_eq!(fs::read(&path).unwrap(), bytes);
    };
    for end in 0..valid.len() {
        reject(&valid[..end]);
    }
    // Bad signature, future version, unknown game, mismatched length, invalid UTF-8.
    for (byte, value) in [(0, b'?'), (6, 2), (7, 255), (25, 1), (26, 0xff)] {
        let mut corrupt = valid.clone();
        corrupt[byte] = value;
        reject(&corrupt);
    }
    let mut blank = valid.clone();
    blank[26..].fill(b' ');
    reject(&blank);
    let mut extra = valid;
    extra.push(0);
    reject(&extra);
}

#[test]
fn bounds_reads_for_both_formats() {
    let home = tempdir().unwrap();
    let project = Project::create(&home.path().join("demo")).unwrap();
    let path = project.manifest_path;
    let mut binary = fs::read(&path).unwrap();
    let limit = 64 * 1024;
    binary[24..26].copy_from_slice(&((limit - 26) as u16).to_le_bytes());
    binary.resize(limit, b'x');
    fs::write(&path, &binary).unwrap();
    assert_eq!(Project::open(&path).unwrap().name.len(), limit - 26);
    binary[24..26].copy_from_slice(&((limit + 1 - 26) as u16).to_le_bytes());
    binary.push(b'x');
    let mut json = LEGACY_JSON.to_vec();
    json.resize(limit + 1, b' ');
    for (path, content) in [(path, binary), (home.path().join(LEGACY), json)] {
        fs::write(&path, &content).unwrap();
        assert_eq!(
            Project::open(&path).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
        assert_eq!(fs::read(path).unwrap(), content);
    }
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
    let contents = "résumé\n";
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
    let path = home.path().join(LEGACY);
    let mut json: serde_json::Value = serde_json::from_slice(LEGACY_JSON).unwrap();
    json["schemaVersion"] = 999.into();
    fs::write(&path, json.to_string()).unwrap();
    assert!(Project::open(&path).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), json.to_string());
    let store = SettingsStore(home.path().to_owned());
    fs::write(store.0.join("settings.json"), "broken").unwrap();
    assert!(store.preferences().is_err());
    assert_eq!(
        fs::read_to_string(store.0.join("settings.json")).unwrap(),
        "broken"
    );
}
