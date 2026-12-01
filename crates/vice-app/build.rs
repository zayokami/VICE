//! Copies `locales/*.json` next to the built executable, where VICE reads them at startup.

use std::{env, fs, path::PathBuf};

fn main() {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let source = manifest.join("../../locales");
    println!("cargo:rerun-if-changed={}", source.display());
    // OUT_DIR is target/<profile>/build/<crate>-<hash>/out; the executable sits in target/<profile>.
    // `ancestors()` starts with OUT_DIR itself, so the profile folder is the fourth one up.
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let Some(profile) = out.ancestors().nth(4) else {
        return;
    };
    let target = profile.join("locales");
    fs::create_dir_all(&target).expect("create the locales output folder");
    for entry in fs::read_dir(&source).expect("read the locales folder") {
        let path = entry.expect("read a locale entry").path();
        if path.extension().is_some_and(|ext| ext == "json") {
            println!("cargo:rerun-if-changed={}", path.display());
            fs::copy(&path, target.join(path.file_name().unwrap())).expect("copy a locale file");
        }
    }
}
