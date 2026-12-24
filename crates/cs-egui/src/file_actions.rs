use std::fs;
use std::io::Write;
use std::path::{self, Path, PathBuf};

use cs_engine::canvas::scene::Part;
use cs_engine::canvas::{Canvas, Palette};
use cs_engine::memdata;
use eframe::egui;
use rfd::FileDialog;

use crate::{McuFileAction, component_library};

pub(super) fn pick_firmware_file() -> Option<PathBuf> {
    FileDialog::new()
        .set_title("Load Firmware")
        .add_filter("Firmware", &["hex", "elf", "bin"])
        .pick_file()
}

pub(super) fn apply_selected_mcu_file(
    canvas: &mut Canvas,
    uid: &str,
    action: McuFileAction,
    path: Option<&Path>,
) -> Result<Option<bool>, String> {
    path.map(|path| apply_mcu_file_action(canvas, uid, action, path))
        .transpose()
}

pub(super) fn reload_mcu_firmware(canvas: &mut Canvas, uid: &str) -> Result<bool, String> {
    let path = canvas
        .firmware_path_for(uid)
        .map(path::absolute)
        .transpose()
        .map_err(|error| format!("Cannot resolve firmware path: {error}"))?
        .unwrap_or_default();
    apply_mcu_file_action(canvas, uid, McuFileAction::ReloadFirmware, &path)
}

/// Yüklemeyi önce kopyada dener; hata mevcut belgeyi ve geçmişini etkilemez.
pub(super) fn load_circuit(canvas: &mut Canvas, path: &Path) -> Result<String, String> {
    let path_text = path
        .to_str()
        .ok_or_else(|| format!("Circuit path is not valid Unicode: {}", path.display()))?;
    if path_text.trim().is_empty() {
        return Err("Enter a circuit file path".into());
    }
    let src = fs::read_to_string(path)
        .map_err(|error| format!("Cannot read {}: {error}", path.display()))?;
    let catalog = component_library::circuit_catalog(Some(path_text), canvas.project_dir())?;
    let mut loaded = canvas.clone();
    loaded.set_catalog(catalog);
    loaded
        .load_circ1(&src, Some(path_text.to_owned()))
        .map_err(|error| format!("Cannot load {}: {error}", path.display()))?;
    *canvas = loaded;
    Ok(src)
}

pub(super) fn export_circuit_image(
    canvas: &Canvas,
    palette: &Palette,
    path: &Path,
) -> Result<(), String> {
    let extension = path.extension().and_then(|ext| ext.to_str()).unwrap_or("");
    if !["png", "jpg", "jpeg", "bmp", "svg"]
        .iter()
        .any(|supported| extension.eq_ignore_ascii_case(supported))
    {
        return Err("Use a .png, .jpg, .jpeg, .bmp or .svg file name".into());
    }
    canvas
        .save_image(path, palette)
        .map_err(|error| format!("Cannot export {}: {error}", path.display()))
}

/// Diskteki metin son bilinen sürümden farklıysa dış değişiklikleri ezmez.
pub(super) fn save_circuit(
    canvas: &mut Canvas,
    source: &mut String,
    path: &Path,
) -> Result<(), String> {
    let extension = path.extension().and_then(|ext| ext.to_str()).unwrap_or("");
    if !extension.eq_ignore_ascii_case("circ1") && !extension.eq_ignore_ascii_case("sim1") {
        return Err("Use Save As to preserve the original file format".into());
    }
    let on_disk = fs::read_to_string(path)
        .map_err(|error| format!("Cannot read {} before saving: {error}", path.display()))?;
    if on_disk != *source {
        return Err(format!(
            "{} changed on disk; reload it or save your work elsewhere before overwriting",
            path.display()
        ));
    }
    let updated = canvas.to_circ1();
    fs::write(path, &updated).map_err(|error| {
        format!(
            "Cannot save {}: {error}. The file may have been partially written.",
            path.display()
        )
    })?;
    *source = updated;
    canvas.mark_saved();
    Ok(())
}

/// Göreli kaynakların anlamı değişmesin diye kayıtlı belgenin klasörünü korur.
/// Yeni dosya oluşturur; mevcut dosyanın üzerine yazmaz.
pub(super) fn save_circuit_as(
    canvas: &mut Canvas,
    source: &mut String,
    current: Option<&Path>,
    path: &Path,
) -> Result<(), String> {
    fn parent(path: &Path) -> &Path {
        path.parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
    }
    let path_text = path.to_str().ok_or("The new path is not valid Unicode")?;
    let extension = path.extension().and_then(|ext| ext.to_str()).unwrap_or("");
    if !extension.eq_ignore_ascii_case("circ1") && !extension.eq_ignore_ascii_case("sim1") {
        return Err("The new circuit must use a .circ1 or .sim1 extension".into());
    }
    if let Some(current) = current {
        let old_dir = fs::canonicalize(parent(current))
            .map_err(|error| format!("Cannot access the original circuit folder: {error}"))?;
        let new_dir = fs::canonicalize(parent(path))
            .map_err(|error| format!("Cannot access the destination folder: {error}"))?;
        if old_dir != new_dir {
            return Err("Save the copy in the same folder to preserve relative file paths".into());
        }
    }
    let updated = canvas.to_circ1();
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| format!("Cannot create {}: {error}", path.display()))?;
    file.write_all(updated.as_bytes()).map_err(|error| {
        format!(
            "Cannot save {}: {error}. A partial file may remain.",
            path.display()
        )
    })?;
    canvas.set_file_path(Some(path_text.to_string()));
    canvas.mark_saved();
    *source = updated;
    Ok(())
}

pub(super) fn apply_sd_card_action(
    canvas: &mut Canvas,
    uid: &str,
    image: Option<&Path>,
    simulation_active: bool,
) -> Result<bool, String> {
    if simulation_active || canvas.sim_running() {
        return Err("Stop the simulation before changing the SD card.".into());
    }
    let item = canvas
        .scene()
        .item_by_id(uid)
        .ok_or_else(|| format!("SD card reader '{uid}' no longer exists"))?;
    let Part::SdCard(card) = &item.kind else {
        return Err(format!("Component '{uid}' is not an SD card reader"));
    };
    let current = &card.file;
    let change = if let Some(image) = image {
        let absolute = path::absolute(image)
            .map_err(|error| format!("Cannot resolve SD image {}: {error}", image.display()))?;
        let file = fs::File::open(&absolute)
            .map_err(|error| format!("Cannot read SD image {}: {error}", absolute.display()))?;
        if !file
            .metadata()
            .map_err(|error| format!("Cannot inspect SD image {}: {error}", absolute.display()))?
            .is_file()
        {
            return Err(format!("SD image is not a file: {}", absolute.display()));
        }
        let image = absolute
            .to_str()
            .ok_or("SD image path is not valid Unicode")?;
        if current == image {
            return Ok(false);
        }
        canvas.load_sd_image(uid, image)
    } else {
        if current.is_empty() {
            return Ok(false);
        }
        canvas.eject_sd_card(uid)
    };
    if !change.history {
        return Err(format!("Cannot update SD card reader '{uid}'"));
    }
    Ok(true)
}

pub(super) fn apply_mcu_file_action(
    canvas: &mut Canvas,
    uid: &str,
    action: McuFileAction,
    path: &Path,
) -> Result<bool, String> {
    let item = canvas
        .scene()
        .item_by_id(uid)
        .ok_or_else(|| format!("MCU '{uid}' no longer exists"))?;
    let Part::Mcu(mcu) = &item.kind else {
        return Err(format!("Component '{uid}' is not an MCU"));
    };
    if path.as_os_str().is_empty() {
        return Err("Choose a file".into());
    }
    let path_buf = if path.is_absolute() {
        path.to_path_buf()
    } else {
        canvas
            .file_path()
            .and_then(|path| Path::new(path).parent())
            .unwrap_or_else(|| Path::new("."))
            .join(path)
    };
    match action {
        McuFileAction::LoadFirmware | McuFileAction::ReloadFirmware => {
            if !path_buf.is_file() {
                return Err(format!("Firmware file not found: {}", path_buf.display()));
            }
            let path_text = path_buf
                .to_str()
                .ok_or("Firmware path is not valid Unicode")?;
            if !canvas.load_firmware_path(uid, path_text).items {
                return Err(format!(
                    "Cannot load firmware into '{uid}': {}. See Console for details.",
                    path_buf.display()
                ));
            }
            Ok(true)
        }
        McuFileAction::LoadEeprom => {
            if mcu.mcu.device.eeprom().is_empty() {
                return Err(format!("MCU '{uid}' has no EEPROM"));
            }
            let path_text = path_buf
                .to_str()
                .ok_or("EEPROM path is not valid Unicode")?;
            if !canvas.load_eeprom_file(uid, path_text).history {
                return Err(format!(
                    "Cannot load EEPROM for '{uid}': {}. See Console for details.",
                    path_buf.display()
                ));
            }
            Ok(true)
        }
        McuFileAction::SaveEeprom => {
            let data = mcu.mcu.device.eeprom();
            if data.is_empty() {
                return Err(format!("MCU '{uid}' has no EEPROM"));
            }
            let extension = path_buf
                .extension()
                .and_then(|ext| ext.to_str())
                .unwrap_or("");
            if !extension.eq_ignore_ascii_case("data") && !extension.eq_ignore_ascii_case("bin") {
                return Err("Use a .data or .bin file name for EEPROM export".into());
            }
            memdata::save_bytes_new(&path_buf, data)?;
            Ok(false)
        }
    }
}

pub(super) fn dropped_path(files: &[egui::DroppedFile]) -> Result<Option<&Path>, &'static str> {
    match files {
        [] => Ok(None),
        [file] => file
            .path
            .as_deref()
            .map(Some)
            .ok_or("The dropped file has no local path"),
        _ => Err("Drop only one circuit file at a time"),
    }
}
