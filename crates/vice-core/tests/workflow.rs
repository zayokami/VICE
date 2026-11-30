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
