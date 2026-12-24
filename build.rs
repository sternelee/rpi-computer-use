use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn theme_filename(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    if path.extension().and_then(|e| e.to_str()) == Some("cua-theme") {
        Some(name.to_owned())
    } else {
        None
    }
}

fn main() {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let themes_dir = manifest.join("themes");
    println!("cargo:rerun-if-changed={}", themes_dir.display());

    let mut names: Vec<String> = fs::read_dir(&themes_dir)
        .expect("read themes directory")
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| theme_filename(&entry.path()))
        .collect();
    names.sort();

    let mut generated = String::from("pub const THEMES: &[(&str, &[u8])] = &[\n");
    for name in names {
        let path = themes_dir.join(&name);
        println!("cargo:rerun-if-changed={}", path.display());
        generated.push_str(&format!(
            "    ({name:?}, include_bytes!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/themes/\", {name:?}))),\n"
        ));
    }
    generated.push_str("];\n");

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    fs::write(out_dir.join("themes.rs"), generated).expect("write embedded themes");
}
