//! Build-time asset work:
//! - copies `locales/*.json` next to the executable, where VICE reads them at startup;
//! - writes `assets/sponsor-*.svg` copies without their white background, because in-app the
//!   page supplies the white quiet zone and GPUI tints the whole SVG one colour;
//! - embeds `assets/VICE_AppIcon.rc` so the executable, window, and taskbar carry the VICE icon.

use std::{
    env, fs,
    path::{Path, PathBuf},
};

fn main() {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());

    let locales = manifest.join("../../locales");
    println!("cargo:rerun-if-changed={}", locales.display());
    // OUT_DIR is target/<profile>/build/<crate>-<hash>/out; the executable sits in target/<profile>.
    // `ancestors()` starts with OUT_DIR itself, so the profile folder is the fourth one up.
    if let Some(profile) = out.ancestors().nth(4) {
        let target = profile.join("locales");
        fs::create_dir_all(&target).expect("create the locales output folder");
        for entry in fs::read_dir(&locales).expect("read the locales folder") {
            let path = entry.expect("read a locale entry").path();
            if path.extension().is_some_and(|ext| ext == "json") {
                println!("cargo:rerun-if-changed={}", path.display());
                fs::copy(&path, target.join(path.file_name().unwrap()))
                    .expect("copy a locale file");
            }
        }
        copy_skills(&manifest.join("../../skills"), &profile.join("skills"));
    }

    let sponsor = manifest.join("../../assets");
    println!("cargo:rerun-if-changed={}", sponsor.display());
    for name in ["sponsor-btc.svg", "sponsor-eth.svg", "sponsor-sol.svg"] {
        let path = sponsor.join(name);
        println!("cargo:rerun-if-changed={}", path.display());
        let svg = fs::read_to_string(&path).expect("read a sponsor code");
        fs::write(out.join(name), without_white_background(&svg)).expect("write a sponsor code");
    }

    #[cfg(windows)]
    embed_icon(&manifest);
}

/// Embeds the icon resource named `1`, which GPUI loads for the window and taskbar.
#[cfg(windows)]
fn embed_icon(manifest: &Path) {
    let assets = manifest.join("../../assets");
    let rc = assets.join("VICE_AppIcon.rc");
    println!("cargo:rerun-if-changed={}", rc.display());
    println!(
        "cargo:rerun-if-changed={}",
        assets.join("VICE_AppIcon.ico").display()
    );
    embed_resource::compile(rc, embed_resource::NONE)
        .manifest_optional()
        .expect("embed the application icon");
}

/// Copies the bundled Agent Skills beside the executable. The MCP server reads
/// them from this folder, so a release always ships tools and instructions
/// together.
fn copy_skills(source: &Path, destination: &Path) {
    println!("cargo:rerun-if-changed={}", source.display());
    if !source.is_dir() {
        return;
    }
    if destination.exists() {
        fs::remove_dir_all(destination).expect("replace the skills output folder");
    }
    copy_skills_dir(source, destination);
}

fn copy_skills_dir(source: &Path, destination: &Path) {
    fs::create_dir_all(destination).expect("create a skills output folder");
    for entry in fs::read_dir(source).expect("read the skills folder") {
        let path = entry.expect("read a skill entry").path();
        let target = destination.join(path.file_name().expect("a skill file name"));
        if path.is_dir() {
            copy_skills_dir(&path, &target);
        } else {
            println!("cargo:rerun-if-changed={}", path.display());
            fs::copy(&path, &target).expect("copy a skill file");
        }
    }
}

/// Removes the opaque white background rectangle, leaving only the dark modules.
/// The fill attribute is matched case-insensitively and in any attribute order.
fn without_white_background(svg: &str) -> String {
    let mut out = String::with_capacity(svg.len());
    let mut rest = svg;
    while let Some(start) = rest.find("<path") {
        let Some(end) = rest[start..].find('>').map(|index| start + index) else {
            break;
        };
        let tag = &rest[start..=end];
        let lower = tag.to_ascii_lowercase();
        let white = lower.contains("fill=\"#fff\"") || lower.contains("fill=\"#ffffff\"");
        if white && tag.trim_end().ends_with("/>") {
            out.push_str(&rest[..start]);
        } else {
            out.push_str(&rest[..=end]);
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}
