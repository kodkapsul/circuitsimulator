use super::*;

#[test]
fn image_export_preserves_history_and_rejects_bad_paths() {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = env::temp_dir().join(format!(
        "cs-egui-image-export-{}-{unique}",
        std::process::id()
    ));
    fs::create_dir(&dir).unwrap();
    let mut canvas = Canvas::empty();
    canvas.set_view_size(160.0, 120.0);
    canvas.add_component_at("Resistor", Point::zero());
    canvas.add_component_at("Battery", Point::new(80.0, 0.0));
    canvas.undo();
    let before = canvas.to_circ1();
    assert!(canvas.can_redo());
    let svg = dir.join("circuit.svg");
    file_actions::export_circuit_image(&canvas, &Palette::light(), &svg).unwrap();
    let content = fs::read_to_string(&svg).unwrap();
    assert!(content.contains("<svg"));
    assert!(content.contains("viewBox"));
    let invalid = dir.join("existing.circ1");
    fs::write(&invalid, "do not overwrite").unwrap();
    assert!(file_actions::export_circuit_image(&canvas, &Palette::light(), &invalid).is_err());
    assert_eq!(fs::read_to_string(&invalid).unwrap(), "do not overwrite");
    assert!(
        file_actions::export_circuit_image(&canvas, &Palette::light(), &dir.join("no-extension"))
            .is_err()
    );
    assert!(
        file_actions::export_circuit_image(
            &canvas,
            &Palette::light(),
            &dir.join("missing").join("circuit.svg")
        )
        .is_err()
    );
    assert_eq!(canvas.to_circ1(), before);
    assert!(canvas.can_redo());
    fs::remove_file(svg).unwrap();
    fs::remove_file(invalid).unwrap();
    fs::remove_dir(dir).unwrap();
}

#[test]
fn mcu_file_actions_target_one_device_and_preserve_existing_exports() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("cs-engine")
        .join("tests")
        .join("fixtures")
        .join("components")
        .join("AVR")
        .join("AVR")
        .join("register_test.sim1");
    let mut canvas = Canvas::new();
    canvas
        .load_circ1(
            r#"<circuit version="1.0.0">
<item itemtype="Mcu" CircId="mega328-1" saveEepr="true" eeprom="1,2," />
<item itemtype="Mcu" CircId="mega328-2" saveEepr="true" eeprom="3,4," />
</circuit>"#,
            Some(fixture.to_string_lossy().into_owned()),
        )
        .unwrap();
    let original = canvas.to_circ1();
    let directory = env::temp_dir().join(format!(
        "cs-egui-mcu-files-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
    ));
    fs::create_dir(&directory).unwrap();
    let firmware = directory.join("firmware.hex");
    let data = directory.join("input.data");
    let export = directory.join("output.data");
    let binary = directory.join("output.bin");
    let invalid = directory.join("invalid.hex");
    fs::write(&firmware, ":020000000000FE\n:00000001FF\n").unwrap();
    fs::write(&data, "25,255,42,").unwrap();
    fs::write(&invalid, "not firmware").unwrap();
    let action = |canvas: &mut Canvas, uid, action, path: &Path| {
        file_actions::apply_selected_mcu_file(canvas, uid, action, Some(path))
            .map(|changed| changed.expect("selected file"))
    };
    for action in [
        McuFileAction::LoadFirmware,
        McuFileAction::LoadEeprom,
        McuFileAction::SaveEeprom,
    ] {
        assert_eq!(
            file_actions::apply_selected_mcu_file(&mut canvas, "mega328-2", action, None).unwrap(),
            None
        );
    }
    assert_eq!(canvas.to_circ1(), original);
    assert!(!canvas.can_undo());
    assert!(
        action(
            &mut canvas,
            "mega328-2",
            McuFileAction::LoadEeprom,
            &directory.join("missing.data")
        )
        .is_err()
    );
    assert!(
        action(
            &mut canvas,
            "missing",
            McuFileAction::LoadFirmware,
            &firmware
        )
        .is_err()
    );
    assert!(
        action(
            &mut canvas,
            "mega328-2",
            McuFileAction::LoadFirmware,
            &directory.join("missing.hex")
        )
        .is_err()
    );
    assert!(
        action(
            &mut canvas,
            "mega328-2",
            McuFileAction::LoadFirmware,
            &invalid
        )
        .is_err()
    );
    assert_eq!(canvas.to_circ1(), original);
    assert!(!canvas.can_undo());
    assert!(
        action(
            &mut canvas,
            "mega328-2",
            McuFileAction::LoadFirmware,
            &firmware
        )
        .unwrap()
    );
    assert_eq!(canvas.firmware_path_for("mega328-2").unwrap(), firmware);
    assert!(canvas.firmware_path_for("mega328-1").is_none());
    canvas.undo();
    assert_eq!(canvas.to_circ1(), original);
    assert_eq!(
        file_actions::apply_selected_mcu_file(
            &mut canvas,
            "mega328-2",
            McuFileAction::LoadFirmware,
            None
        )
        .unwrap(),
        None
    );
    assert!(canvas.can_redo());
    canvas.redo();
    fs::write(&firmware, ":020000000100FD\n:00000001FF\n").unwrap();
    assert!(file_actions::reload_mcu_firmware(&mut canvas, "mega328-2").unwrap());
    let Part::Mcu(mcu) = &canvas.scene().item_by_id("mega328-2").unwrap().kind else {
        panic!("MCU")
    };
    assert_eq!(mcu.mcu.device.flash_word(0), Some(1));

    assert!(action(&mut canvas, "mega328-2", McuFileAction::LoadEeprom, &data).unwrap());
    let Part::Mcu(mcu) = &canvas.scene().item_by_id("mega328-2").unwrap().kind else {
        panic!("MCU")
    };
    assert_eq!(&mcu.mcu.device.eeprom()[..3], &[25, 255, 42]);
    let Part::Mcu(other) = &canvas.scene().item_by_id("mega328-1").unwrap().kind else {
        panic!("MCU")
    };
    assert_eq!(&other.mcu.device.eeprom()[..2], &[1, 2]);
    assert!(!action(&mut canvas, "mega328-2", McuFileAction::SaveEeprom, &export).unwrap());
    let exported = fs::read(&export).unwrap();
    assert!(action(&mut canvas, "mega328-2", McuFileAction::SaveEeprom, &export).is_err());
    assert_eq!(fs::read(&export).unwrap(), exported);
    assert!(!action(&mut canvas, "mega328-2", McuFileAction::SaveEeprom, &binary).unwrap());
    assert_eq!(&fs::read(&binary).unwrap()[..3], &[25, 255, 42]);
    canvas.undo();
    let Part::Mcu(mcu) = &canvas.scene().item_by_id("mega328-2").unwrap().kind else {
        panic!("MCU")
    };
    assert_eq!(&mcu.mcu.device.eeprom()[..2], &[3, 4]);
    canvas.redo();
    let mut reloaded = vec![0; 1024];
    memdata::load_bytes(&export, &mut reloaded).unwrap();
    assert_eq!(&reloaded[..3], &[25, 255, 42]);
    fs::remove_file(&firmware).unwrap();
    let before_failed_reload = canvas.to_circ1();
    assert!(file_actions::reload_mcu_firmware(&mut canvas, "mega328-2").is_err());
    assert_eq!(canvas.to_circ1(), before_failed_reload);
    for path in [&data, &export, &binary, &invalid] {
        fs::remove_file(path).unwrap();
    }
    fs::remove_dir(&directory).unwrap();
}

#[test]
fn simulation_eeprom_is_saved_for_enabled_mcus_and_reloaded() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("cs-engine")
        .join("tests")
        .join("fixtures")
        .join("components")
        .join("AVR")
        .join("AVR")
        .join("register_test.sim1");
    let original = r#"<circuit version="1.0.0">
<item itemtype="Mcu" CircId="mega328-1" saveEepr="true" />
<item itemtype="Mcu" CircId="mega328-2" saveEepr="false" eeprom="4,5," />
<item itemtype="Mcu" CircId="mega328-3" saveEepr="true" eeprom="9,8," />
</circuit>"#;
    let mut canvas = Canvas::new();
    canvas
        .load_circ1(original, Some(path.to_string_lossy().into_owned()))
        .unwrap();
    let mut worker = Worker::start(
        original.into(),
        path.to_string_lossy().into_owned(),
        egui::Context::default(),
        None,
    )
    .unwrap();
    let (sender, receiver) = std::sync::mpsc::channel();
    worker
        .inspect(move |canvas| {
            let circuit = canvas.running_circuit_mut().expect("running circuit");
            let mut written = 0;
            for (id, mcu) in circuit.mcus_mut() {
                let bytes: &[u8] = match id {
                    "mega328-1" => &[0, 0, 0, 65],
                    "mega328-2" => &[33, 44],
                    "mega328-3" => &[25, 255, 42],
                    _ => panic!("unexpected MCU: {id}"),
                };
                for (address, value) in bytes.iter().copied().enumerate() {
                    mcu.device.set_eeprom(address, value);
                }
                written += 1;
            }
            assert_eq!(written, 3);
            sender.send(()).unwrap();
        })
        .unwrap();
    receiver.recv_timeout(Duration::from_secs(10)).unwrap();
    worker.stop().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let images = loop {
        if let Some(event) = worker.next_event() {
            match event {
                SimulationEvent::Eeprom(images) => break images,
                SimulationEvent::Failed(error) => panic!("{error}"),
                _ => {}
            }
        }
        assert!(Instant::now() < deadline, "timed out waiting for EEPROM");
        thread::sleep(Duration::from_millis(5));
    };
    worker.join().unwrap();
    assert_eq!(images.len(), 2);
    assert_eq!(images[0].0, "mega328-1");
    assert_eq!(&images[0].1[..4], &[0, 0, 0, 65]);
    assert_eq!(images[1].0, "mega328-3");
    assert_eq!(&images[1].1[..3], &[25, 255, 42]);
    let before = canvas.to_circ1();
    let mut invalid_images = images.clone();
    invalid_images.push(("missing".into(), vec![1]));
    assert!(app_simulation::apply_eeprom_images(&mut canvas, &invalid_images).is_err());
    assert_eq!(canvas.to_circ1(), before);
    app_simulation::apply_eeprom_images(&mut canvas, &images).unwrap();
    let Part::Mcu(disabled) = &canvas.scene().item_by_id("mega328-2").unwrap().kind else {
        panic!("expected MCU");
    };
    assert_eq!(&disabled.mcu.device.eeprom()[..2], &[4, 5]);
    assert!(canvas.is_modified());
    let next_source = app_simulation::simulation_source(&canvas, original);
    assert!(
        next_source.contains("eeprom=\"0,0,0,65,\""),
        "{next_source}"
    );

    let directory = env::temp_dir().join(format!(
        "cs-egui-eeprom-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&directory).unwrap();
    let saved_path = directory.join("circuit.sim1");
    fs::write(&saved_path, original).unwrap();
    let mut source = original.to_string();
    file_actions::save_circuit(&mut canvas, &mut source, &saved_path).unwrap();
    let saved = fs::read_to_string(&saved_path).unwrap();
    let mut reloaded = Canvas::new();
    reloaded
        .load_circ1(&saved, Some(path.to_string_lossy().into_owned()))
        .unwrap();
    let item = reloaded.scene().item_by_id("mega328-1").unwrap();
    let Part::Mcu(mcu) = &item.kind else {
        panic!("expected MCU");
    };
    assert_eq!(&mcu.mcu.device.eeprom()[..4], &[0, 0, 0, 65]);
    let item = reloaded.scene().item_by_id("mega328-3").unwrap();
    let Part::Mcu(mcu) = &item.kind else {
        panic!("expected MCU");
    };
    assert_eq!(&mcu.mcu.device.eeprom()[..3], &[25, 255, 42]);
    assert!(
        saved
            .lines()
            .find(|line| line.contains("mega328-3"))
            .unwrap()
            .contains("eeprom=\"25,255,42,\"")
    );
    assert!(
        saved
            .lines()
            .find(|line| line.contains("mega328-2"))
            .unwrap()
            .contains("eeprom=\"\"")
    );
    let mut restarted = Worker::start(
        saved,
        path.to_string_lossy().into_owned(),
        egui::Context::default(),
        None,
    )
    .unwrap();
    let (sender, receiver) = std::sync::mpsc::channel();
    restarted
        .inspect(move |canvas| {
            let images: HashMap<_, _> = canvas
                .running_circuit()
                .expect("running circuit")
                .mcus()
                .map(|(id, mcu)| (id.to_string(), mcu.device.eeprom().to_vec()))
                .collect();
            sender.send(images).unwrap();
        })
        .unwrap();
    let images = receiver.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(&images["mega328-1"][..4], &[0, 0, 0, 65]);
    assert_eq!(&images["mega328-3"][..3], &[25, 255, 42]);
    restarted.stop().unwrap();
    restarted.join().unwrap();
    fs::remove_file(saved_path).unwrap();
    fs::remove_dir(directory).unwrap();
}

#[test]
fn untitled_circuit_can_simulate_and_save_without_overwriting() {
    let directory = env::temp_dir().join(format!(
        "cs-egui-untitled-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&directory).unwrap();
    let path = directory.join("new.circ1");
    let mut canvas = Canvas::empty();
    let mut source = canvas.to_circ1();
    assert!(canvas.scene().is_empty());
    assert!(!canvas.is_modified());
    assert!(canvas.add_component_at("Resistor", Point::zero()).items);
    let mut worker = Worker::start(
        app_simulation::simulation_source(&canvas, &source),
        String::new(),
        egui::Context::default(),
        None,
    )
    .unwrap();
    let (sender, receiver) = std::sync::mpsc::channel();
    worker
        .inspect(move |canvas| {
            sender
                .send((
                    canvas.file_path().map(str::to_owned),
                    canvas.scene().items().len(),
                ))
                .unwrap();
        })
        .unwrap();
    assert_eq!(
        receiver.recv_timeout(Duration::from_secs(10)).unwrap(),
        (None, 1)
    );
    worker.stop().unwrap();
    worker.join().unwrap();

    fs::write(&path, "existing file").unwrap();
    assert!(file_actions::save_circuit_as(&mut canvas, &mut source, None, &path).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "existing file");
    assert!(canvas.is_modified());
    fs::remove_file(&path).unwrap();
    file_actions::save_circuit_as(&mut canvas, &mut source, None, &path).unwrap();
    assert_eq!(canvas.file_path(), path.to_str());
    assert!(!canvas.is_modified());
    let mut loaded = Canvas::empty();
    file_actions::load_circuit(&mut loaded, &path).unwrap();
    assert_eq!(loaded.scene().items().len(), 1);
    fs::remove_file(path).unwrap();
    fs::remove_dir(directory).unwrap();
}

#[test]
fn saving_edits_preserves_external_changes_and_can_create_a_copy() {
    let directory = env::temp_dir().join(format!(
        "cs-egui-save-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&directory).unwrap();
    let path = directory.join("original.circ1");
    let copy = directory.join("copy.circ1");
    let legacy = directory.join("legacy.sim2");
    let original = Canvas::with_demo_divider().to_circ1();
    fs::write(&path, &original).unwrap();
    fs::write(&legacy, &original).unwrap();
    let mut canvas = Canvas::new();
    let mut source = file_actions::load_circuit(&mut canvas, &path).unwrap();
    canvas
        .try_set_prop_text_for("Resistor-1", "Resistance".into(), "2 kΩ".into())
        .unwrap();
    file_actions::save_circuit(&mut canvas, &mut source, &path).unwrap();
    assert!(!canvas.is_modified());
    let mut reloaded = Canvas::new();
    file_actions::load_circuit(&mut reloaded, &path).unwrap();
    assert_eq!(
        reloaded
            .scene()
            .item_by_id("Resistor-1")
            .unwrap()
            .resistance(),
        2_000.0
    );

    canvas
        .try_set_prop_text_for("Resistor-1", "Resistance".into(), "3 kΩ".into())
        .unwrap();
    fs::write(&path, "changed externally").unwrap();
    assert!(file_actions::save_circuit(&mut canvas, &mut source, &path).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "changed externally");
    assert!(canvas.is_modified());
    assert!(file_actions::save_circuit(&mut canvas, &mut source, &legacy).is_err());
    assert_eq!(fs::read_to_string(&legacy).unwrap(), original);

    file_actions::save_circuit_as(&mut canvas, &mut source, Some(&path), &copy).unwrap();
    assert!(!canvas.is_modified());
    assert_eq!(canvas.file_path(), copy.to_str());
    assert!(file_actions::save_circuit_as(&mut canvas, &mut source, Some(&path), &copy).is_err());
    file_actions::load_circuit(&mut reloaded, &copy).unwrap();
    assert_eq!(
        reloaded
            .scene()
            .item_by_id("Resistor-1")
            .unwrap()
            .resistance(),
        3_000.0
    );
    fs::remove_file(&path).unwrap();
    fs::remove_file(&copy).unwrap();
    fs::remove_file(&legacy).unwrap();
    fs::remove_dir(&directory).unwrap();
}

#[test]
fn sd_card_actions_preserve_history_and_reject_invalid_or_running_edits() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let directory = env::temp_dir().join(format!("cs-egui-sd-{}-{unique}", process::id()));
    fs::create_dir(&directory).unwrap();
    let image = directory.join("card.img");
    fs::write(&image, [0xA5; 512]).unwrap();
    let mut canvas = Canvas::empty();
    let uid = canvas.scene_mut().add_sdcard(0.0, 0.0);
    canvas.mark_saved();
    assert!(file_actions::apply_sd_card_action(&mut canvas, &uid, Some(&image), true).is_err());
    assert!(
        file_actions::apply_sd_card_action(&mut canvas, &uid, Some(&directory), false).is_err()
    );
    assert!(
        file_actions::apply_sd_card_action(
            &mut canvas,
            &uid,
            Some(&directory.join("missing.img")),
            false
        )
        .is_err()
    );
    assert!(!canvas.is_modified());
    assert!(file_actions::apply_sd_card_action(&mut canvas, &uid, Some(&image), false).unwrap());
    assert!(canvas.is_modified());
    assert!(!file_actions::apply_sd_card_action(&mut canvas, &uid, Some(&image), false).unwrap());
    let source = canvas.to_circ1();
    let mut reloaded = Canvas::empty();
    reloaded.load_circ1(&source, None).unwrap();
    let circuit = reloaded.scene().to_circuit();
    let Kind::SdCard { spi, .. } = &circuit.comp(&uid).unwrap().kind else {
        panic!("expected SD card");
    };
    assert!(spi.card_inserted);
    assert_eq!(spi.memory[0], 0xA5);
    assert!(file_actions::apply_sd_card_action(&mut canvas, &uid, None, false).unwrap());
    let circuit = canvas.scene().to_circuit();
    let Kind::SdCard { spi, .. } = &circuit.comp(&uid).unwrap().kind else {
        panic!("expected SD card");
    };
    assert!(!spi.card_inserted);
    canvas.undo();
    assert_eq!(canvas.to_circ1(), source);
    canvas.redo();
    assert!(!file_actions::apply_sd_card_action(&mut canvas, &uid, None, false).unwrap());
    assert!(file_actions::apply_sd_card_action(&mut canvas, "missing", None, false).is_err());
    fs::remove_file(image).unwrap();
    fs::remove_dir(directory).unwrap();
}

#[test]
fn loading_failures_preserve_the_open_circuit() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("cs-engine")
        .join("tests")
        .join("fixtures");
    let first = fixtures.join("divider.sim1");
    let second = fixtures.join("batch").join("and_ok.sim1");
    let invalid = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let mut canvas = Canvas::new();
    file_actions::load_circuit(&mut canvas, &first).expect("load first circuit");
    let original = canvas.to_circ1();
    for path in [Path::new(""), invalid.as_path(), &invalid.join("missing")] {
        assert!(file_actions::load_circuit(&mut canvas, path).is_err());
        assert_eq!(canvas.to_circ1(), original);
        assert_eq!(canvas.file_path(), first.to_str());
    }
    file_actions::load_circuit(&mut canvas, &second).expect("load second circuit");
    assert_eq!(canvas.file_path(), second.to_str());
    assert_ne!(canvas.to_circ1(), original);
}

#[test]
fn dropped_files_require_one_local_path() {
    let path = PathBuf::from("circuit.sim1");
    let file = egui::DroppedFile {
        path: Some(path.clone()),
        ..Default::default()
    };
    assert_eq!(file_actions::dropped_path(&[]), Ok(None));
    assert_eq!(
        file_actions::dropped_path(std::slice::from_ref(&file)),
        Ok(Some(path.as_path()))
    );
    assert!(file_actions::dropped_path(&[file.clone(), file]).is_err());
    assert!(file_actions::dropped_path(&[egui::DroppedFile::default()]).is_err());
}
