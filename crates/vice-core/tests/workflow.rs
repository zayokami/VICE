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
fn every_game_keeps_its_vicepf_byte_and_round_trips() {
    // Saved projects depend on these bytes. Add new games with new values only.
    assert_eq!(
        Game::ALL.map(|game| (game as u8, game.label())),
        [
            (2, "Grand Theft Auto IV"),
            (5, "Grand Theft Auto V Legacy"),
            (6, "Grand Theft Auto V Enhanced"),
            (1, "Grand Theft Auto VI"),
            (3, "Red Dead Redemption"),
            (7, "Red Dead Redemption 2"),
            (4, "Max Payne 3"),
            (0, "Other Game"),
        ]
    );
    let home = tempdir().unwrap();
    for game in Game::ALL {
        let project =
            Project::create_for_game(&home.path().join(format!("game-{}", game as u8)), game)
                .unwrap();
        assert_eq!(fs::read(&project.manifest_path).unwrap()[7], game as u8);
        assert_eq!(Project::open(&project.manifest_path).unwrap().game, game);
    }
}

#[test]
fn game_grouping_labels_and_notes_stay_consistent() {
    let expected = [
        (
            Game::GtaIv,
            Some("Grand Theft Auto"),
            "IV",
            Some("The Complete Edition"),
        ),
        (Game::GtaVLegacy, Some("Grand Theft Auto"), "V Legacy", None),
        (
            Game::GtaVEnhanced,
            Some("Grand Theft Auto"),
            "V Enhanced",
            None,
        ),
        (
            Game::GtaVi,
            Some("Grand Theft Auto"),
            "VI",
            Some("Future release"),
        ),
        (
            Game::Rdr,
            Some("Red Dead Redemption"),
            "Red Dead Redemption",
            Some("Includes Undead Nightmare"),
        ),
        (
            Game::Rdr2,
            Some("Red Dead Redemption"),
            "Red Dead Redemption 2",
            None,
        ),
        (Game::MaxPayne3, Some("Max Payne"), "3", None),
        (
            Game::Generic,
            None,
            "Other Game",
            Some("Any project folder"),
        ),
    ];
    assert_eq!(Game::ALL.len(), expected.len());
    for (game, series, short, note) in expected {
        assert_eq!(game.series(), series, "{game:?}");
        assert_eq!(game.short_label(), short, "{game:?}");
        assert_eq!(game.note(), note, "{game:?}");
    }
}

#[test]
fn default_projects_use_generic() {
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
    #[cfg(windows)]
    assert_eq!(
        Project::open(&home.path().join("Vice.Project.json"))
            .unwrap()
            .id,
        project.id
    );
    let other = home.path().join("other.json");
    assert_eq!(
        Project::open(&other).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    let disguised = home.path().join("other.vicepf");
    fs::write(&disguised, LEGACY_JSON).unwrap();
    assert_eq!(
        Project::open(&disguised).unwrap_err().kind(),
        ErrorKind::InvalidData
    );
}

#[test]
fn a_manifest_directory_or_directory_link_is_rejected() {
    let home = tempdir().unwrap();
    let directory = home.path().join("folder.VICEPF");
    fs::create_dir(&directory).unwrap();
    let error = Project::open(&directory).unwrap_err();
    #[cfg(windows)]
    assert_eq!(error.kind(), ErrorKind::PermissionDenied, "{error}");
    #[cfg(unix)]
    {
        assert_eq!(error.kind(), ErrorKind::InvalidInput, "{error}");
        assert!(error.to_string().contains("regular file"), "{error}");
    }

    let target = home.path().join("target");
    fs::create_dir(&target).unwrap();
    let link = home.path().join("linked.VICEPF");
    link_dir(&target, &link);
    let error = Project::open(&link).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput, "{error}");
    assert!(
        error.to_string().contains("Links are not supported"),
        "{error}"
    );
}

#[cfg(windows)]
#[test]
fn a_file_symlink_manifest_is_rejected() {
    let home = tempdir().unwrap();
    let project = Project::create(&home.path().join("real")).unwrap();
    let link = home.path().join("linked.VICEPF");
    match std::os::windows::fs::symlink_file(&project.manifest_path, &link) {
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
    let error = Project::open(&link).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput, "{error}");
    assert!(error.to_string().contains("regular file"), "{error}");
}

#[test]
fn empty_vicepf_reports_an_incomplete_header() {
    let home = tempdir().unwrap();
    let path = home.path().join(MANIFEST);
    fs::write(&path, []).unwrap();

    let error = Project::open(&path).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidData);
    assert_eq!(error.to_string(), "Incomplete VICEPF header.");
    assert_eq!(fs::read(&path).unwrap(), b"");
}

#[test]
fn rejects_corrupt_or_unsupported_binary_records_without_rewriting() {
    let home = tempdir().unwrap();
    let project = Project::create(&home.path().join("demo")).unwrap();
    let path = project.manifest_path;
    let valid = fs::read(&path).unwrap();
    let reject = |bytes: &[u8], reason: &str| {
        fs::write(&path, bytes).unwrap();
        let error = Project::open(&path).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert!(error.to_string().contains(reason), "{error}");
        assert_eq!(fs::read(&path).unwrap(), bytes);
    };
    for end in 1..26 {
        reject(&valid[..end], "Incomplete VICEPF header");
    }
    for end in 26..valid.len() {
        reject(&valid[..end], "Incorrect VICEPF project name length");
    }
    for (byte, value, reason) in [
        (0, b'?', "Invalid VICEPF signature"),
        (6, 2, "Unsupported VICEPF version 2"),
        (7, 8, "Unknown VICEPF game identifier"),
        (7, 255, "Unknown VICEPF game identifier"),
        (25, 1, "Incorrect VICEPF project name length"),
        (26, 0xff, "not valid UTF-8"),
    ] {
        let mut corrupt = valid.clone();
        corrupt[byte] = value;
        reject(&corrupt, reason);
    }
    let mut blank = valid.clone();
    blank[26..].fill(b' ');
    reject(&blank, "project name is missing");
    let mut extra = valid;
    extra.push(0);
    reject(&extra, "Incorrect VICEPF project name length");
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
    let legacy_path = home.path().join(LEGACY);
    json.resize(limit, b' ');
    fs::write(&legacy_path, &json).unwrap();
    assert_eq!(Project::open(&legacy_path).unwrap().name, "Old project");
    json.push(b' ');
    for (path, content) in [(path, binary), (legacy_path, json)] {
        fs::write(&path, &content).unwrap();
        let error = Project::open(&path).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert!(error.to_string().contains("64 KiB"), "{error}");
        assert_eq!(fs::read(path).unwrap(), content);
    }
}

#[test]
fn create_never_adopts_an_existing_directory() {
    let home = tempdir().unwrap();
    let original = home.path().join(MANIFEST);
    fs::write(&original, "original").unwrap();
    assert_eq!(
        Project::create(home.path()).unwrap_err().kind(),
        ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read_to_string(original).unwrap(), "original");
}

#[test]
fn a_whitespace_only_folder_name_is_rejected_before_anything_is_created() {
    let home = tempdir().unwrap();
    // U+00A0 is whitespace for `str::trim` but legal in file names.
    let folder = home.path().join("\u{a0}");
    fs::create_dir(&folder).unwrap();
    let error = Project::create(&folder).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    assert!(error.to_string().contains("valid name"), "{error}");
}

#[test]
fn competing_creators_leave_only_the_winning_project_manifest() {
    use std::{sync::Barrier, thread};

    let home = tempdir().unwrap();
    let root = home.path().join("shared");
    let start = Barrier::new(2);
    let create = |game| {
        start.wait();
        Project::create_for_game(&root, game)
    };
    let results = thread::scope(|scope| {
        let other = scope.spawn(|| create(Game::Generic));
        [create(Game::GtaVi), other.join().unwrap()]
    });
    let (winner, loser) = match &results {
        [Ok(project), Err(error)] | [Err(error), Ok(project)] => (project, error),
        other => panic!("expected exactly one successful creation: {other:?}"),
    };
    assert_eq!(loser.kind(), ErrorKind::AlreadyExists);
    let entries = fs::read_dir(&root)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>();
    assert_eq!(entries, [root.join(MANIFEST)]);
    let saved = Project::open(&entries[0]).unwrap();
    assert_eq!(
        (saved.id, saved.game, saved.name.as_str()),
        (winner.id, winner.game, "shared")
    );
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
    assert_eq!(
        project
            .entries(Path::new("assets/../.."))
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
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
fn walk_lists_the_whole_project_without_following_links() {
    let home = tempdir().unwrap();
    let project = Project::create(&home.path().join("demo")).unwrap();
    for folder in ["stream/textures", "stream/Models", "meta", "港口"] {
        fs::create_dir_all(project.root.join(folder)).unwrap();
    }
    for file in [
        "stream/textures/wall.dds",
        "stream/Models/crane.ydr",
        "meta/handling.meta",
        "港口/标志.dds",
    ] {
        fs::write(project.root.join(file), b"x").unwrap();
    }
    let outside = home.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("secret.dds"), b"x").unwrap();
    link_dir(&outside, &project.root.join("linked"));

    let walk = project.walk(|| false).unwrap();
    let paths: Vec<_> = walk
        .entries
        .iter()
        .map(|entry| entry.relative.to_string_lossy().replace('\\', "/"))
        .collect();
    assert_eq!(
        paths,
        [
            "linked",
            "meta",
            "meta/handling.meta",
            "project.VICEPF",
            "stream",
            "stream/Models",
            "stream/Models/crane.ydr",
            "stream/textures",
            "stream/textures/wall.dds",
            "港口",
            "港口/标志.dds",
        ]
    );
    let linked = walk
        .entries
        .iter()
        .find(|e| e.relative == Path::new("linked"))
        .unwrap();
    assert_eq!(linked.kind, EntryKind::Link);
    assert!(walk.unreadable.is_empty());
}

#[test]
fn walk_from_lists_only_the_chosen_subtree_and_keeps_the_root_error() {
    let home = tempdir().unwrap();
    let project = Project::create(&home.path().join("demo")).unwrap();
    for folder in ["stream/textures", "stream/Models", "meta"] {
        fs::create_dir_all(project.root.join(folder)).unwrap();
    }
    for file in [
        "stream/textures/wall.dds",
        "stream/Models/crane.ydr",
        "meta/handling.meta",
    ] {
        fs::write(project.root.join(file), b"x").unwrap();
    }

    let walk = project.walk_from(Path::new("stream"), || false).unwrap();
    let paths: Vec<_> = walk
        .entries
        .iter()
        .map(|entry| entry.relative.to_string_lossy().replace('\\', "/"))
        .collect();
    assert_eq!(
        paths,
        [
            "stream/Models",
            "stream/Models/crane.ydr",
            "stream/textures",
            "stream/textures/wall.dds",
        ]
    );
    assert!(walk.unreadable.is_empty());
    assert_eq!(
        project
            .walk_from(Path::new("stream"), || true)
            .unwrap_err()
            .kind(),
        ErrorKind::Interrupted
    );
    assert_eq!(
        project
            .walk_from(Path::new("missing"), || false)
            .unwrap_err()
            .kind(),
        ErrorKind::NotFound
    );
}

#[test]
fn walk_stops_when_cancelled_and_fails_only_for_an_unreadable_root() {
    let home = tempdir().unwrap();
    let project = Project::create(&home.path().join("demo")).unwrap();
    assert_eq!(
        project.walk(|| true).unwrap_err().kind(),
        ErrorKind::Interrupted
    );
    fs::remove_dir_all(&project.root).unwrap();
    assert_eq!(
        project.walk(|| false).unwrap_err().kind(),
        ErrorKind::NotFound
    );
}

#[cfg(windows)]
#[test]
fn walk_reports_an_unreadable_subfolder_instead_of_failing() {
    let home = tempdir().unwrap();
    let project = Project::create(&home.path().join("demo")).unwrap();
    let blocked = project.root.join("blocked");
    fs::create_dir(&blocked).unwrap();
    fs::write(blocked.join("hidden.txt"), b"x").unwrap();
    icacls(&blocked, &["/deny", "*S-1-1-0:(RD)"]);
    let walk = project.walk(|| false);
    icacls(&blocked, &["/remove:d", "*S-1-1-0"]);
    let walk = walk.unwrap();
    assert_eq!(walk.unreadable, [Path::new("blocked").to_owned()]);
    assert!(
        walk.entries
            .iter()
            .any(|entry| entry.relative == Path::new("blocked"))
    );
    assert!(
        walk.entries
            .iter()
            .all(|entry| entry.relative != Path::new("blocked/hidden.txt"))
    );
    assert_eq!(
        fs::read(blocked.join("hidden.txt")).unwrap(),
        b"x",
        "the walk must not delete or alter blocked content"
    );
}

#[cfg(windows)]
fn icacls(path: &Path, args: &[&str]) {
    let output = std::process::Command::new("icacls")
        .arg(path)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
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
fn legacy_preferences_default_only_the_missing_fields() {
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
    assert!(prefs.collapsed_sections.is_empty());
    assert_eq!(prefs.language, None);
    // Safety-facing switches default to on for records written before they existed.
    assert!(prefs.edit_locked);
    assert!(prefs.edit_lock_prompt);
    assert!(prefs.show_background_activity);
    assert!(prefs.use_local_archive_keys);

    prefs.inspector_width = 350.;
    prefs.collapsed_sections = vec!["Grand Theft Auto".into()];
    store.save_preferences(&prefs).unwrap();
    let reloaded = store.preferences().unwrap();
    assert_eq!(reloaded.inspector_width, 350.);
    assert_eq!(reloaded.collapsed_sections, ["Grand Theft Auto"]);
}

#[test]
fn background_job_limits_are_clamped_to_the_supported_range() {
    let home = tempdir().unwrap();
    let store = SettingsStore(home.path().join("settings"));
    let mut prefs = Preferences {
        background_jobs: Some(64),
        ..Preferences::default()
    };
    store.save_preferences(&prefs).unwrap();
    assert_eq!(store.preferences().unwrap().background_jobs, Some(32));
    prefs.background_jobs = Some(1);
    store.save_preferences(&prefs).unwrap();
    assert_eq!(store.preferences().unwrap().background_jobs, Some(2));
    prefs.background_jobs = None;
    store.save_preferences(&prefs).unwrap();
    assert_eq!(store.preferences().unwrap().background_jobs, None);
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
        inspector_width: 350.,
        default_directory: Some(home.path().join("projects")),
        last_game_directory: Some(home.path().join("games")),
        collapsed_sections: vec!["Red Dead Redemption".into()],
        language: Some("ru".into()),
        edit_locked: false,
        edit_lock_prompt: false,
        editor_soft_wrap: true,
        editor_whitespace: true,
        show_background_activity: false,
        reopen_last_project: true,
        use_local_archive_keys: false,
        background_jobs: Some(3),
        ijm_port: 48700,
        mods_directory: Some(home.path().join("mods")),
    };
    store.save_preferences(&Preferences::default()).unwrap();
    store.save_preferences(&settings).unwrap();
    let mut history = Vec::new();
    Recent::record(&mut history, &project, true);
    Recent::record(&mut history, &project, false);
    store.save_history(&history).unwrap();
    let reopened = SettingsStore(store.0);
    let prefs = reopened.preferences().unwrap();
    assert_eq!(prefs.explorer_width, settings.explorer_width);
    assert_eq!(prefs.inspector_width, settings.inspector_width);
    assert_eq!(prefs.default_directory, settings.default_directory);
    assert_eq!(prefs.collapsed_sections, settings.collapsed_sections);
    assert_eq!(prefs.language, settings.language);
    assert_eq!(
        (prefs.editor_soft_wrap, prefs.editor_whitespace),
        (true, true)
    );
    assert_eq!((prefs.edit_locked, prefs.edit_lock_prompt), (false, false));
    assert_eq!(
        (
            prefs.show_background_activity,
            prefs.reopen_last_project,
            prefs.use_local_archive_keys,
            prefs.background_jobs,
        ),
        (false, true, false, Some(3))
    );
    assert_eq!(prefs.ijm_port, 48700);
    assert_eq!(prefs.mods_directory, settings.mods_directory);
    assert_eq!(
        (prefs.dark, prefs.compact),
        (settings.dark, settings.compact)
    );
    let history = reopened.history().unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].id, project.id);
    assert_eq!(history[0].name, project.name);
    assert_eq!(history[0].path, project.manifest_path);
    assert!(!history[0].created);
    assert_eq!(Project::open(&history[0].path).unwrap().id, project.id);
}

#[test]
fn legacy_manifest_errors_identify_the_failure_and_preserve_the_file() {
    let home = tempdir().unwrap();
    let path = home.path().join(LEGACY);
    for (record, kind, reason) in [
        ("{", ErrorKind::UnexpectedEof, "EOF"),
        ("broken", ErrorKind::InvalidData, "line 1"),
        (
            r#"{"name":42}"#,
            ErrorKind::InvalidData,
            "expected a string",
        ),
        (
            r#"{"schemaVersion":1,"name":"old"}"#,
            ErrorKind::InvalidData,
            "projectId",
        ),
        (
            r#"{"project":{"name":"new"},"schemaVersion":9}"#,
            ErrorKind::InvalidData,
            "Unsupported legacy manifest version 9",
        ),
    ] {
        fs::write(&path, record).unwrap();
        let error = Project::open(&path).unwrap_err();
        assert_eq!(error.kind(), kind, "{error}");
        assert!(error.to_string().contains(reason), "{error}");
        assert_eq!(fs::read(&path).unwrap(), record.as_bytes());
        assert!(!home.path().join(MANIFEST).exists());
    }
}

#[test]
fn settings_and_history_errors_identify_the_failure_and_preserve_the_file() {
    let home = tempdir().unwrap();
    let store = SettingsStore(home.path().to_owned());
    assert_eq!(
        store.preferences().unwrap().dark,
        Preferences::default().dark
    );
    assert!(store.history().unwrap().is_empty());

    for (file, invalid, missing_field) in [
        ("settings.json", r#"{"version":1,"data":{}}"#, "dark"),
        ("history.json", r#"{"version":1,"data":[{}]}"#, "id"),
    ] {
        let path = store.0.join(file);
        for (record, kind, reason) in [
            ("{", ErrorKind::UnexpectedEof, "EOF"),
            ("broken", ErrorKind::InvalidData, "line 1"),
            (
                r#"{"data":false}"#,
                ErrorKind::InvalidData,
                "invalid type: boolean",
            ),
            (invalid, ErrorKind::InvalidData, missing_field),
            (
                r#"{"data":"new layout","version":7}"#,
                ErrorKind::InvalidData,
                "Unsupported storage format version 7",
            ),
        ] {
            fs::write(&path, record).unwrap();
            let error = match file {
                "settings.json" => store.preferences().unwrap_err(),
                _ => store.history().unwrap_err(),
            };
            assert_eq!(error.kind(), kind, "{file}: {error}");
            assert!(error.to_string().contains(reason), "{file}: {error}");
            assert_eq!(fs::read(&path).unwrap(), record.as_bytes());
        }
    }
}

#[test]
fn a_damaged_storage_file_falls_back_to_the_last_good_backup() {
    let home = tempdir().unwrap();
    let store = SettingsStore(home.path().to_owned());
    let first = Preferences {
        compact: true,
        ..Default::default()
    };
    let second = Preferences {
        dark: false,
        ..Default::default()
    };
    store.save_preferences(&first).unwrap();
    assert!(!store.0.join("settings.json.bak").exists());
    store.save_preferences(&second).unwrap();
    assert!(store.0.join("settings.json.bak").exists());

    let project = Project::create(&home.path().join("demo")).unwrap();
    let mut history = Vec::new();
    Recent::record(&mut history, &project, true);
    store.save_history(&history).unwrap();
    history.clear();
    store.save_history(&history).unwrap();

    fs::write(store.0.join("settings.json"), "{bad").unwrap();
    let (prefs, recovered) = store.preferences_recovering().unwrap();
    assert!(recovered);
    assert!(prefs.compact);
    // The damaged primary is preserved until the next save replaces it.
    assert_eq!(fs::read(store.0.join("settings.json")).unwrap(), b"{bad");

    fs::write(store.0.join("history.json"), "broken").unwrap();
    let (history, recovered) = store.history_recovering().unwrap();
    assert!(recovered);
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].id, project.id);

    // A missing primary starts fresh instead of resurrecting an old backup.
    fs::remove_file(store.0.join("settings.json")).unwrap();
    let (prefs, recovered) = store.preferences_recovering().unwrap();
    assert!(!recovered);
    assert!(!prefs.compact);
}

#[test]
fn an_unreadable_primary_is_an_error_even_when_a_backup_exists() {
    let home = tempdir().unwrap();
    let store = SettingsStore(home.path().to_owned());
    store.save_preferences(&Preferences::default()).unwrap();
    store.save_preferences(&Preferences::default()).unwrap();
    assert!(store.0.join("settings.json.bak").is_file());
    fs::remove_file(store.0.join("settings.json")).unwrap();
    fs::create_dir(store.0.join("settings.json")).unwrap();
    let error = store.preferences_recovering().unwrap_err();
    assert_ne!(error.kind(), ErrorKind::InvalidData, "{error}");
    assert!(!store.0.join("settings.json").is_file());
}

#[test]
fn hidden_vice_store_is_never_listed() {
    let dir = tempdir().unwrap();
    let project = Project::create(&dir.path().join("demo")).unwrap();
    fs::write(project.root.join("visible.txt"), b"x").unwrap();
    fs::create_dir_all(project.root.join(".vice/mods")).unwrap();
    fs::write(project.root.join(".vice/mods/state.json"), b"{}").unwrap();
    let root_entries = project.entries(Path::new("")).unwrap();
    assert!(root_entries.iter().all(|entry| {
        !entry
            .relative
            .to_string_lossy()
            .eq_ignore_ascii_case(".vice")
    }));
    assert!(project.walk(|| false).unwrap().entries.iter().all(|entry| {
        !entry
            .relative
            .to_string_lossy()
            .eq_ignore_ascii_case(".vice")
    }));
}
