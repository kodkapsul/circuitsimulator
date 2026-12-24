#[cfg(windows)]
use std::ffi::OsString;
#[cfg(windows)]
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use super::*;
use crate::monitor as mcu_monitor;

#[test]
fn subcircuit_inspector_hides_only_primary_mcu_firmware_duplicate() {
    let nested = r#"<circuit version="1.0.0">
<item itemtype="QemuDevice" CircId="Esp32-1" Program="hidden.bin" />
<item itemtype="QemuDevice" CircId="Esp32-2" mainComp="true" Program="main.bin" />
<item itemtype="QemuDevice" CircId="Esp32-3" mainComp="true" Program="other.bin" />
</circuit>"#;
    let item = Item::subcircuit(
        "Devkit-1",
        0.0,
        0.0,
        "Devkit",
        Default::default(),
        nested,
        None,
        false,
    );
    let groups = properties::inspector_groups(&item);
    let main = groups.iter().find(|group| group.name == "Main").unwrap();
    assert!(main.rows.iter().any(|row| row.name == "Program"));
    let primary = groups.iter().find(|group| group.name == "Esp32-2").unwrap();
    assert!(
        !primary
            .rows
            .iter()
            .any(|row| row.name.ends_with(":Program"))
    );
    assert!(
        primary
            .rows
            .iter()
            .any(|row| row.name == "exposed:Esp32-2:Args")
    );
    let secondary = groups.iter().find(|group| group.name == "Esp32-3").unwrap();
    assert!(
        secondary
            .rows
            .iter()
            .any(|row| row.name == "exposed:Esp32-3:Program")
    );
}

#[test]
fn register_watch_adds_updates_and_removes_entries() {
    fn frame(
        ctx: &egui::Context,
        registers: &[RegisterValue],
        watched: &mut Vec<WatchedRegister>,
        watch_tab: bool,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640.0, 300.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    if watch_tab {
                        mcu_monitor::watch_table(ui, registers, watched);
                    } else {
                        mcu_monitor::register_table(ui, registers, "port", watched);
                    }
                });
            },
        )
    }
    fn click(pos: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }
    let ctx = egui::Context::default();
    let mut registers = vec![
        RegisterValue {
            name: "PORTB".into(),
            address: 0x25,
            value: Some(0x12),
        },
        RegisterValue {
            name: "SREG".into(),
            address: 0x5F,
            value: Some(0x80),
        },
    ];
    let mut watched = Vec::new();
    frame(&ctx, &registers, &mut watched, false, vec![]);
    let output = frame(&ctx, &registers, &mut watched, false, vec![]);
    assert!(!painted_text(&output).iter().any(|text| text == "SREG"));
    let pos = text_position(&output, "Watch");
    frame(&ctx, &registers, &mut watched, false, click(pos, true));
    frame(&ctx, &registers, &mut watched, false, click(pos, false));
    assert_eq!(watched.len(), 1);
    assert_eq!(watched[0].name, "PORTB");
    assert_eq!(watched[0].address, 0x25);

    registers[0].value = Some(0xA5);
    frame(&ctx, &registers, &mut watched, true, vec![]);
    let output = frame(&ctx, &registers, &mut watched, true, vec![]);
    let text = painted_text(&output);
    assert!(text.iter().any(|text| text == "PORTB"));
    assert!(text.iter().any(|text| text == "0xA5"));
    let output = frame(&ctx, &[], &mut watched, true, vec![]);
    assert!(
        painted_text(&output)
            .iter()
            .any(|text| text == "Unavailable")
    );
    let pos = text_position(&output, "Remove");
    frame(&ctx, &[], &mut watched, true, click(pos, true));
    frame(&ctx, &[], &mut watched, true, click(pos, false));
    assert!(watched.is_empty());
    let output = frame(&ctx, &[], &mut watched, true, vec![]);
    assert!(
        painted_text(&output)
            .iter()
            .any(|text| text == "Add registers from the Registers tab.")
    );
}

#[test]
fn component_properties_require_double_click_while_stopped() {
    fn frame(
        ctx: &egui::Context,
        canvas: &mut Canvas,
        enabled: bool,
        time: f64,
        events: Vec<egui::Event>,
    ) -> (egui::Rect, bool) {
        let mut rect = egui::Rect::NOTHING;
        let mut selected = false;
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640.0, 300.0),
                )),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let size = ui.available_size();
                    canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                    let (area, response) =
                        ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                    rect = area;
                    canvas_input::select_on_click(canvas, &response, enabled);
                    selected = canvas_input::inspect_double_click(canvas, &response, enabled);
                });
            },
        );
        (rect, selected)
    }
    fn click(pos: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }

    let ctx = egui::Context::default();
    let mut canvas = Canvas::with_demo_divider();
    let original = canvas.to_circ1();
    let (rect, _) = frame(&ctx, &mut canvas, false, 0.0, vec![]);
    let point = canvas.viewport().map_from_circuit(Point::new(0.0, 0.0));
    let pos = rect.min + egui::vec2(point.x as f32, point.y as f32);
    frame(&ctx, &mut canvas, false, 0.10, click(pos, true));
    frame(&ctx, &mut canvas, false, 0.15, click(pos, false));
    frame(&ctx, &mut canvas, false, 0.20, click(pos, true));
    let (_, selected) = frame(&ctx, &mut canvas, false, 0.25, click(pos, false));
    assert!(!selected);
    assert!(!canvas.scene().any_selected());

    frame(&ctx, &mut canvas, true, 1.00, click(pos, true));
    let (_, selected) = frame(&ctx, &mut canvas, true, 1.05, click(pos, false));
    assert!(!selected);
    assert!(canvas.scene().any_selected());
    frame(&ctx, &mut canvas, true, 1.15, click(pos, true));
    let (_, selected) = frame(&ctx, &mut canvas, true, 1.20, click(pos, false));
    assert!(selected);
    let item = canvas
        .scene()
        .items()
        .iter()
        .find(|item| item.selected)
        .unwrap();
    assert_eq!(item.id, "Resistor-1");
    let value = item.prop_text("Resistance").unwrap();
    let mut editor = PropertyEditor::default();
    let output = ctx.run(egui::RawInput::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            properties::properties_contents(ui, &mut canvas, &mut editor);
        });
    });
    let text = painted_text(&output);
    assert!(text.contains(&"Resistor-1".to_string()));
    assert!(text.contains(&i18n::tr("Resistance")));
    assert!(text.contains(&value));
    assert_eq!(canvas.to_circ1(), original);
    assert!(!canvas.is_modified());
}

#[test]
fn firmware_property_picker_targets_selected_mcu_and_preserves_history_on_cancel() {
    fn image_position(output: &egui::FullOutput) -> Option<egui::Pos2> {
        fn find(shape: &egui::Shape) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Mesh(mesh) if mesh.texture_id != egui::TextureId::Managed(0) => {
                    Some(mesh.calc_bounds().center())
                }
                egui::Shape::Rect(rect) if rect.brush.is_some() => Some(rect.rect.center()),
                egui::Shape::Vec(shapes) => shapes.iter().find_map(find),
                _ => None,
            }
        }
        output.shapes.iter().find_map(|shape| find(&shape.shape))
    }

    fn frame(
        ctx: &egui::Context,
        canvas: &mut Canvas,
        editor: &mut PropertyEditor,
        events: Vec<egui::Event>,
        selected: Option<PathBuf>,
    ) -> (egui::FullOutput, bool, bool) {
        let mut changed = false;
        let mut picker_called = false;
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 1000.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    changed |=
                        properties::properties_contents_with_picker(ui, canvas, editor, || {
                            picker_called = true;
                            selected.clone()
                        });
                });
            },
        );
        (output, changed, picker_called)
    }

    fn click(pos: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }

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
<item itemtype="Mcu" CircId="mega328-1" />
<item itemtype="Mcu" CircId="mega328-2" />
</circuit>"#,
            Some(fixture.to_string_lossy().into_owned()),
        )
        .unwrap();
    canvas.scene_mut().items_mut()[1].selected = true;
    let original = canvas.to_circ1();
    let ctx = egui::Context::default();
    let mut editor = PropertyEditor::default();
    frame(&ctx, &mut canvas, &mut editor, vec![], None);
    let (output, _, _) = frame(&ctx, &mut canvas, &mut editor, vec![], None);
    let pos = image_position(&output)
        .unwrap_or_else(|| panic!("firmware browse icon; painted: {:?}", painted_text(&output)));

    editor.drafts.insert("Program".into(), "draft.hex".into());
    frame(&ctx, &mut canvas, &mut editor, click(pos, true), None);
    let (_, changed, picker_called) =
        frame(&ctx, &mut canvas, &mut editor, click(pos, false), None);
    assert!(picker_called);
    assert!(!changed);
    assert_eq!(canvas.to_circ1(), original);
    assert!(!canvas.can_undo());
    assert_eq!(editor.drafts.get("Program").unwrap(), "draft.hex");

    #[cfg(windows)]
    let pos = {
        let invalid = PathBuf::from(OsString::from_wide(&[0xD800]));
        frame(&ctx, &mut canvas, &mut editor, click(pos, true), None);
        let (_, changed, picker_called) = frame(
            &ctx,
            &mut canvas,
            &mut editor,
            click(pos, false),
            Some(invalid),
        );
        assert!(picker_called);
        assert!(!changed);
        assert_eq!(
            editor.error.as_deref(),
            Some("Firmware path is not valid Unicode")
        );
        assert_eq!(editor.drafts.get("Program").unwrap(), "draft.hex");
        assert_eq!(canvas.to_circ1(), original);
        let (output, _, _) = frame(&ctx, &mut canvas, &mut editor, vec![], None);
        image_position(&output).unwrap()
    };

    let firmware = env::temp_dir().join(format!(
        "cs-egui-property-{}-{}.hex",
        process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::write(&firmware, ":020000000000FE\n:00000001FF\n").unwrap();
    frame(&ctx, &mut canvas, &mut editor, click(pos, true), None);
    let (_, changed, picker_called) = frame(
        &ctx,
        &mut canvas,
        &mut editor,
        click(pos, false),
        Some(firmware.clone()),
    );
    assert!(picker_called);
    assert!(changed);
    assert!(editor.error.is_none());
    assert_eq!(canvas.firmware_path_for("mega328-2").unwrap(), firmware);
    assert!(canvas.firmware_path_for("mega328-1").is_none());
    canvas.undo();
    assert_eq!(canvas.to_circ1(), original);
    canvas.redo();
    assert_eq!(canvas.firmware_path_for("mega328-2").unwrap(), firmware);
    fs::remove_file(firmware).unwrap();

    let mut resistor = Canvas::with_demo_divider();
    resistor.scene_mut().items_mut()[0].selected = true;
    let mut resistor_editor = PropertyEditor::default();
    let (output, _, _) = frame(&ctx, &mut resistor, &mut resistor_editor, vec![], None);
    assert!(image_position(&output).is_none());
}

#[test]
fn edited_properties_reach_the_simulation_worker() {
    let mut canvas = Canvas::with_demo_divider();
    let original = canvas.to_circ1();
    canvas
        .try_set_prop_text_for("Resistor-1", "Resistance".into(), "2 kΩ".into())
        .unwrap();
    let source = app_simulation::simulation_source(&canvas, &original);
    let mut worker = Worker::start(
        source,
        "edited.circ1".into(),
        egui::Context::default(),
        None,
    )
    .expect("start worker");
    let (sender, receiver) = std::sync::mpsc::channel();
    worker
        .inspect(move |canvas| {
            let resistance = canvas
                .scene()
                .item_by_id("Resistor-1")
                .unwrap()
                .resistance();
            sender.send(resistance).unwrap();
        })
        .unwrap();
    assert_eq!(
        receiver.recv_timeout(Duration::from_secs(10)).unwrap(),
        2_000.0
    );
    worker.stop().unwrap();
    worker.join().unwrap();
}

#[test]
fn property_window_applies_values_and_reports_invalid_input() {
    fn frame(
        ctx: &egui::Context,
        canvas: &mut Canvas,
        editor: &mut PropertyEditor,
        events: Vec<egui::Event>,
    ) -> (egui::FullOutput, bool) {
        let mut changed = false;
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640.0, 1200.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    changed = properties::properties_contents(ui, canvas, editor);
                });
            },
        );
        (output, changed)
    }
    fn click(pos: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }
    let ctx = egui::Context::default();
    let mut canvas = Canvas::with_demo_divider();
    canvas.scene_mut().select_only(1);
    let original = canvas.to_circ1();
    let mut editor = PropertyEditor::default();
    frame(&ctx, &mut canvas, &mut editor, vec![]);
    editor
        .drafts
        .insert("Resistance".into(), "not a value".into());
    let (output, _) = frame(&ctx, &mut canvas, &mut editor, vec![]);
    let label = text_position(&output, &i18n::tr("Resistance"));
    let pos = row_text_position(&output, "Apply", label.y);
    frame(&ctx, &mut canvas, &mut editor, click(pos, true));
    let (_, changed) = frame(&ctx, &mut canvas, &mut editor, click(pos, false));
    assert!(!changed);
    assert!(editor.error.is_some());
    assert_eq!(canvas.to_circ1(), original);

    editor.drafts.insert("Resistance".into(), "2 kΩ".into());
    let (output, _) = frame(&ctx, &mut canvas, &mut editor, vec![]);
    let label = text_position(&output, &i18n::tr("Resistance"));
    let pos = row_text_position(&output, "Apply", label.y);
    frame(&ctx, &mut canvas, &mut editor, click(pos, true));
    let (_, changed) = frame(&ctx, &mut canvas, &mut editor, click(pos, false));
    assert!(changed);
    assert!(editor.error.is_none());
    assert_eq!(
        canvas
            .scene()
            .item_by_id("Resistor-1")
            .unwrap()
            .resistance(),
        2_000.0
    );
    assert!(canvas.is_modified());
    let (output, _) = frame(&ctx, &mut canvas, &mut editor, vec![]);
    let label = text_position(&output, &i18n::tr("Resistance"));
    let show = row_text_position(&output, "Show", label.y);
    frame(&ctx, &mut canvas, &mut editor, click(show, true));
    let (_, changed) = frame(&ctx, &mut canvas, &mut editor, click(show, false));
    assert!(changed);
    assert!(!canvas.scene().item_by_id("Resistor-1").unwrap().show_val);
    canvas.undo();
    assert!(canvas.scene().item_by_id("Resistor-1").unwrap().show_val);
    let (output, _) = frame(&ctx, &mut canvas, &mut editor, vec![]);
    let label = text_position(&output, "Label");
    let show = row_text_position(&output, "Show", label.y);
    frame(&ctx, &mut canvas, &mut editor, click(show, true));
    let (_, changed) = frame(&ctx, &mut canvas, &mut editor, click(show, false));
    assert!(changed);
    assert!(canvas.scene().item_by_id("Resistor-1").unwrap().show_id);
    canvas.undo();
    assert!(!canvas.scene().item_by_id("Resistor-1").unwrap().show_id);

    let nested = r#"<circuit version="1.0.0">
<item itemtype="Resistor" CircId="R-1" label="First resistor" mainComp="true" Resistance="1 kΩ" />
<item itemtype="Resistor" CircId="R-2" label="Second resistor" mainComp="true" Resistance="2 kΩ" />
<item itemtype="Resistor" CircId="R-3" label="Hidden resistor" Resistance="3 kΩ" />
</circuit>"#;
    let ctx = egui::Context::default();
    let mut canvas = Canvas::empty();
    canvas.scene_mut().add_saved_item(Item::subcircuit(
        "Sub-1",
        0.0,
        0.0,
        "Sub",
        Default::default(),
        nested,
        None,
        false,
    ));
    canvas.scene_mut().select_only(0);
    let mut editor = PropertyEditor::default();
    let (output, _) = frame(&ctx, &mut canvas, &mut editor, vec![]);
    text_position(&output, "First resistor");
    text_position(&output, "Second resistor");
    let groups = properties::inspector_groups(canvas.scene().item_by_id("Sub-1").unwrap());
    assert!(!groups.iter().any(|group| group.name == "Hidden resistor"));
    assert!(
        groups
            .iter()
            .flat_map(|group| &group.rows)
            .any(|row| { row.name == "exposed:R-2:Resistance" && !row.can_show })
    );
    let original = canvas.to_circ1();
    editor
        .drafts
        .insert("exposed:R-1:Resistance".into(), "invalid".into());
    editor
        .drafts
        .insert("exposed:R-2:Resistance".into(), "4 kΩ".into());
    let (output, _) = frame(&ctx, &mut canvas, &mut editor, vec![]);
    let label = text_position(&output, &i18n::tr("Resistance"));
    let apply = row_text_position(&output, "Apply", label.y);
    frame(&ctx, &mut canvas, &mut editor, click(apply, true));
    let (_, changed) = frame(&ctx, &mut canvas, &mut editor, click(apply, false));
    assert!(!changed);
    assert!(editor.error.is_some());
    assert_eq!(canvas.to_circ1(), original);

    editor
        .drafts
        .insert("exposed:R-1:Resistance".into(), "5 kΩ".into());
    let (output, _) = frame(&ctx, &mut canvas, &mut editor, vec![]);
    let label = text_position(&output, &i18n::tr("Resistance"));
    let apply = row_text_position(&output, "Apply", label.y);
    frame(&ctx, &mut canvas, &mut editor, click(apply, true));
    let (_, changed) = frame(&ctx, &mut canvas, &mut editor, click(apply, false));
    assert!(changed);
    assert!(editor.error.is_none());
    assert_eq!(
        editor
            .drafts
            .get("exposed:R-2:Resistance")
            .map(String::as_str),
        Some("4 kΩ")
    );
    let Part::Subcircuit(subc) = &canvas.scene().item_by_id("Sub-1").unwrap().kind else {
        panic!("expected subcircuit");
    };
    let exposed = subcircuit::exposed_items(&subc.nested_src);
    assert_eq!(
        exposed[0].part.get_prop_text("Resistance").as_deref(),
        Some("5 kΩ")
    );
    assert_eq!(
        exposed[1].part.get_prop_text("Resistance").as_deref(),
        Some("2 kΩ")
    );
}

#[test]
fn monitor_grids_show_memory_and_follow_flash_pc() {
    let ctx = egui::Context::default();
    let input = || egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(640.0, 180.0),
        )),
        ..Default::default()
    };
    let data: Vec<u8> = (0..17).collect();
    let output = ctx.run(input(), |ctx| {
        egui::CentralPanel::default()
            .show(ctx, |ui| mcu_monitor::memory_grid(ui, &data, "test_ram"));
    });
    let text = painted_text(&output);
    assert!(text.iter().any(|text| text == "0x0010"));
    assert!(text.iter().any(|text| text == "10"));

    let mut snapshot = RegisterSnapshot {
        id: "MCU-1".into(),
        pc: Some(80),
        status: None,
        status_bits: Vec::new(),
        word_size: 2,
        ram: Vec::new(),
        flash: vec![0; 128],
        eeprom: Vec::new(),
        registers: Vec::new(),
    };
    snapshot.flash[80] = 0xC0DE;
    let output = ctx.run(input(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            mcu_monitor::flash_grid(ui, &snapshot, true, true);
        });
    });
    let text = painted_text(&output);
    assert!(text.iter().any(|text| text == "0x00A0"), "{text:?}");
    assert!(text.iter().any(|text| text == "C0DE"), "{text:?}");
}

#[test]
fn component_memory_grid_virtualizes_large_images() {
    let ctx = egui::Context::default();
    let data = vec![0u8; 1 << 24];
    let mut selected = 0;
    let output = ctx.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(640.0, 180.0),
            )),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                mcu_monitor::memory_grid_selectable(ui, &data, "large_memory", Some(&mut selected));
            });
        },
    );
    assert!(output.shapes.len() < 5_000);
    assert!(painted_text(&output).iter().any(|text| text == "ASCII"));
}

#[test]
fn simulation_log_keeps_the_latest_entries_in_order() {
    let mut log = VecDeque::new();
    app_simulation::append_simulation_log(
        &mut log,
        (0..MAX_SIMULATION_LOG_ENTRIES + 2).map(|i| LogEntry {
            text: i.to_string(),
            level: logging::LogLevel::Default,
        }),
    );
    assert_eq!(log.len(), MAX_SIMULATION_LOG_ENTRIES);
    assert_eq!(log.front().unwrap().text, "2");
    assert_eq!(log.back().unwrap().text, "1001");
}
