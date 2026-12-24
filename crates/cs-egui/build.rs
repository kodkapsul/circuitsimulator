use std::env;
use std::error::Error;
use std::fs;
use std::io;
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn Error>> {
    let icons = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").ok_or("missing manifest path")?)
        .join("..")
        .join("..")
        .join("resources")
        .join("icons")
        .join("components");
    println!("cargo:rerun-if-changed={}", icons.display());
    let mut entries = fs::read_dir(&icons)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    let mut source = String::from("static COMPONENT_ICONS: &[(&str, &[u8])] = &[\n");
    for entry in entries {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("svg") {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| io::Error::other("component icon name is not UTF-8"))?;
        let path = path
            .to_str()
            .ok_or_else(|| io::Error::other("component icon path is not UTF-8"))?;
        source.push_str(&format!("    ({name:?}, include_bytes!({path:?})),\n"));
    }
    source.push_str("];\n");
    let output = PathBuf::from(env::var_os("OUT_DIR").ok_or("missing output path")?)
        .join("component_icons.rs");
    fs::write(&output, source)?;
    println!("cargo:rustc-env=CS_COMPONENT_ICONS={}", output.display());

    let ui_icons = icons.parent().ok_or("missing icon directory")?.join("ui");
    let mut source = String::from("static UI_ICONS: &[(&str, &[u8])] = &[\n");
    for name in ["play_arrow.svg", "pause.svg", "stop.svg", "file_open.svg"] {
        let path = ui_icons.join(name);
        println!("cargo:rerun-if-changed={}", path.display());
        let path = path
            .to_str()
            .ok_or_else(|| io::Error::other("UI icon path is not UTF-8"))?;
        source.push_str(&format!("    ({name:?}, include_bytes!({path:?})),\n"));
    }
    source.push_str("];\n");
    let output =
        PathBuf::from(env::var_os("OUT_DIR").ok_or("missing output path")?).join("ui_icons.rs");
    fs::write(&output, source)?;
    println!("cargo:rustc-env=CS_UI_ICONS={}", output.display());
    Ok(())
}
