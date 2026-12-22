use std::fs::OpenOptions;
use std::io::Write;
use std::path::{self, Path};

use cs_engine::canvas::Canvas;
use cs_engine::canvas::scene::Part;
use cs_engine::components::{ComponentChange, ShapeKind};
use cs_engine::wav::WavData;

pub fn load_audio(
    canvas: &mut Canvas,
    uid: &str,
    path: &Path,
    simulation_active: bool,
) -> Result<bool, String> {
    if simulation_active || canvas.sim_running() {
        return Err("Stop the simulation before loading audio.".into());
    }
    let item = canvas
        .scene()
        .item_by_id(uid)
        .ok_or_else(|| format!("Wave generator '{uid}' no longer exists"))?;
    let Part::WaveGen(wave) = &item.kind else {
        return Err(format!("Component '{uid}' is not a wave generator"));
    };
    let path = path::absolute(path)
        .map_err(|error| format!("Cannot resolve audio file {}: {error}", path.display()))?;
    let path_text = path
        .to_str()
        .ok_or("Audio file path is not valid Unicode")?;
    let wav = WavData::from_file(&path)?;
    if wav.samples.is_empty() {
        return Err(format!("Audio file has no samples: {}", path.display()));
    }
    let mut updated = wave.clone();
    updated.set_wav_data(path_text.to_owned(), wav);
    if *wave == updated {
        return Ok(false);
    }
    let persistent_changed = wave.file != updated.file
        || wave.wave_type != updated.wave_type
        || wave.freq_hz != updated.freq_hz;
    let mut change = ComponentChange::document(uid);
    if !persistent_changed {
        change = change.no_undo();
    }
    let change = canvas.apply_component_edit(change, move |scene| {
        let Some(item) = scene.item_by_id_mut(uid) else {
            return false;
        };
        let Part::WaveGen(wave) = &mut item.kind else {
            return false;
        };
        *wave = updated;
        true
    });
    if !change.items {
        return Err(format!("Cannot update wave generator '{uid}'"));
    }
    Ok(true)
}

pub fn load_image(
    canvas: &mut Canvas,
    uid: &str,
    path: &Path,
    simulation_active: bool,
) -> Result<bool, String> {
    if simulation_active || canvas.sim_running() {
        return Err("Stop the simulation before loading an image.".into());
    }
    let path = path::absolute(path)
        .map_err(|error| format!("Cannot resolve image {}: {error}", path.display()))?;
    canvas
        .try_load_image_file(uid, &path)
        .map(|change| change.history)
}

pub fn save_image(canvas: &Canvas, uid: &str, path: &Path) -> Result<(), String> {
    let item = canvas
        .scene()
        .item_by_id(uid)
        .ok_or_else(|| format!("Image component '{uid}' no longer exists"))?;
    let Part::Shape(shape) = &item.kind else {
        return Err(format!("Component '{uid}' is not an image"));
    };
    if shape.shape_kind != ShapeKind::Image {
        return Err(format!("Component '{uid}' is not an image"));
    }
    let extension = path.extension().and_then(|ext| ext.to_str()).unwrap_or("");
    if !extension.eq_ignore_ascii_case("png") {
        return Err("Use a .png file name for image export.".into());
    }
    let image = shape
        .image_pixmap
        .as_ref()
        .ok_or_else(|| format!("Image data for '{uid}' is unavailable"))?;
    let data = image.encode_png().ok_or("Cannot encode image as PNG")?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| format!("Cannot create image {}: {error}", path.display()))?;
    file.write_all(&data).map_err(|error| {
        format!(
            "Cannot write image {} (may be incomplete): {error}",
            path.display()
        )
    })
}

#[cfg(test)]
mod tests {
    use std::env;
    use std::fs;
    use std::path::PathBuf;
    use std::process;
    use std::sync::mpsc;
    use std::time::Duration;
    use std::time::{SystemTime, UNIX_EPOCH};

    use cs_engine::components::{WaveType, shape};

    use super::*;

    fn test_directory() -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = env::temp_dir().join(format!("cs-media-{}-{unique} & test", process::id()));
        fs::create_dir(&path).unwrap();
        path
    }

    fn wav(samples: &[i16], sample_rate: u32) -> Vec<u8> {
        let len = samples.len() as u32 * 2;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + len).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&sample_rate.to_le_bytes());
        bytes.extend_from_slice(&(sample_rate * 2).to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&len.to_le_bytes());
        for sample in samples {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn wav_loading_updates_waveform_and_preserves_history_on_failure() {
        let dir = test_directory();
        let input = dir.join("sound.wav");
        let invalid = dir.join("invalid.wav");
        let empty = dir.join("empty.wav");
        fs::write(&input, wav(&[i16::MIN, i16::MAX], 100)).unwrap();
        fs::write(&invalid, b"not a wav").unwrap();
        fs::write(&empty, wav(&[], 100)).unwrap();
        let mut canvas = Canvas::empty();
        let uid = canvas.scene_mut().add_wave_gen(0.0, 0.0);
        canvas.mark_saved();
        assert!(load_audio(&mut canvas, &uid, &input, true).is_err());
        assert!(load_audio(&mut canvas, &uid, &invalid, false).is_err());
        assert!(load_audio(&mut canvas, &uid, &empty, false).is_err());
        assert!(load_audio(&mut canvas, "missing", &input, false).is_err());
        assert!(!canvas.is_modified());
        assert!(load_audio(&mut canvas, &uid, &input, false).unwrap());
        assert!(canvas.is_modified());
        let item = canvas.scene().item_by_id(&uid).unwrap();
        let Part::WaveGen(wave) = &item.kind else {
            panic!("expected wave generator")
        };
        assert_eq!(wave.wave_type, WaveType::Wav);
        assert_eq!(wave.freq_hz, 100.0);
        assert_eq!(wave.wav_data.as_ref().unwrap().as_slice(), &[0.0, 1.0]);
        let saved = canvas.to_circ1();
        let mut reloaded = Canvas::empty();
        reloaded.load_circ1(&saved, None).unwrap();
        let circuit = reloaded.scene().to_circuit();
        let generator = circuit.comp(&uid).unwrap();
        assert_eq!(generator.wavegen_calc_vout(0), 0.0);
        assert_eq!(generator.wavegen_calc_vout(10_000_000_000), 1.0);
        let mut worker = crate::simulation::Worker::start(
            saved.clone(),
            String::new(),
            eframe::egui::Context::default(),
            None,
        )
        .unwrap();
        let (sender, receiver) = mpsc::channel();
        let worker_uid = uid.clone();
        worker
            .inspect(move |canvas| {
                let generator = canvas.running_circuit().unwrap().comp(&worker_uid).unwrap();
                sender
                    .send(generator.wavegen_calc_vout(10_000_000_000))
                    .unwrap();
            })
            .unwrap();
        assert_eq!(receiver.recv_timeout(Duration::from_secs(10)).unwrap(), 1.0);
        worker.stop().unwrap();
        worker.join().unwrap();
        canvas.undo();
        assert!(canvas.can_redo());
        assert!(load_audio(&mut canvas, &uid, &invalid, false).is_err());
        assert!(canvas.can_redo());
        canvas.redo();
        assert_eq!(canvas.to_circ1(), saved);
        assert!(!load_audio(&mut canvas, &uid, &input, false).unwrap());
        fs::write(&input, wav(&[0, i16::MAX], 100)).unwrap();
        canvas.mark_saved();
        assert!(load_audio(&mut canvas, &uid, &input, false).unwrap());
        assert!(!canvas.is_modified());
        fs::remove_file(input).unwrap();
        fs::remove_file(invalid).unwrap();
        fs::remove_file(empty).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn image_load_export_and_embedding_preserve_pixels_and_files() {
        let dir = test_directory();
        let input = dir.join("pixel.bmp");
        let output = dir.join("export.png");
        let invalid = dir.join("invalid.png");
        let mut bmp = vec![0u8; 58];
        bmp[..2].copy_from_slice(b"BM");
        bmp[2..6].copy_from_slice(&58u32.to_le_bytes());
        bmp[10..14].copy_from_slice(&54u32.to_le_bytes());
        bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
        bmp[18..22].copy_from_slice(&1u32.to_le_bytes());
        bmp[22..26].copy_from_slice(&1u32.to_le_bytes());
        bmp[26..28].copy_from_slice(&1u16.to_le_bytes());
        bmp[28..30].copy_from_slice(&24u16.to_le_bytes());
        bmp[34..38].copy_from_slice(&4u32.to_le_bytes());
        bmp[54..57].copy_from_slice(&[30, 20, 10]);
        fs::write(&input, bmp).unwrap();
        fs::write(&invalid, b"bad image").unwrap();
        let mut external = Canvas::empty();
        let external_uid = external.scene_mut().add_shape("Image", 0.0, 0.0);
        load_image(&mut external, &external_uid, &input, false).unwrap();
        let mut reloaded = Canvas::empty();
        reloaded.load_circ1(&external.to_circ1(), None).unwrap();
        let Part::Shape(shape) = &reloaded.scene().item_by_id(&external_uid).unwrap().kind else {
            panic!("expected image")
        };
        assert!(shape.bck_data.is_empty());
        assert_eq!(
            shape.image_pixmap.as_ref().unwrap().pixel(0, 0),
            Some([10, 20, 30, 255])
        );
        let mut canvas = Canvas::empty();
        let uid = canvas.scene_mut().add_shape("Image", 0.0, 0.0);
        canvas.set_prop_bool_for(&uid, "Embeed_bck".into(), true);
        canvas.mark_saved();
        assert!(load_image(&mut canvas, &uid, &input, true).is_err());
        assert!(load_image(&mut canvas, &uid, &invalid, false).is_err());
        assert!(!canvas.is_modified());
        assert!(load_image(&mut canvas, &uid, &input, false).unwrap());
        let saved = canvas.to_circ1();
        canvas.undo();
        assert!(canvas.can_redo());
        assert!(load_image(&mut canvas, &uid, &invalid, false).is_err());
        assert!(canvas.can_redo());
        canvas.redo();
        assert_eq!(canvas.to_circ1(), saved);
        fs::remove_file(input).unwrap();
        let mut restored = Canvas::empty();
        restored.load_circ1(&saved, None).unwrap();
        save_image(&restored, &uid, &output).unwrap();
        let exported = fs::read(&output).unwrap();
        assert!(exported.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert_eq!(
            shape::decode_image_bytes(&exported).unwrap().pixel(0, 0),
            Some([10, 20, 30, 255])
        );
        assert!(save_image(&restored, &uid, &output).is_err());
        assert_eq!(fs::read(&output).unwrap(), exported);
        assert!(save_image(&restored, &uid, &dir.join("wrong.jpg")).is_err());
        assert!(load_image(&mut restored, "missing", &invalid, false).is_err());
        fs::remove_file(output).unwrap();
        fs::remove_file(invalid).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
