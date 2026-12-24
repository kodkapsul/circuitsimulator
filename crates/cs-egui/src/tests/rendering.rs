use super::*;

#[test]
fn canvas_origin_has_fixed_screen_size_and_cursor_uses_scene_coordinates() {
    let ctx = egui::Context::default();
    let mut canvas = Canvas::empty();
    canvas.set_view_size(400.0, 300.0);
    canvas.set_center(40.0, -25.0);
    let rect = egui::Rect::from_min_size(egui::pos2(100.0, 70.0), egui::vec2(400.0, 300.0));
    let render = |canvas: &Canvas| {
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 800.0),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    canvas_render::paint_canvas_origin(ui, canvas, rect, &Palette::light());
                });
            },
        );
        output
            .shapes
            .into_iter()
            .filter_map(|shape| match shape.shape {
                egui::Shape::LineSegment { points, .. } if shape.clip_rect == rect => Some(points),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let first = render(&canvas);
    assert_eq!(first.len(), 2);
    assert_eq!(first[0][0], egui::pos2(256.0, 245.0));
    assert_eq!(first[0][0].distance(first[0][1]), 8.0);
    canvas.set_zoom(3.0);
    let zoomed = render(&canvas);
    assert_eq!(zoomed.len(), 2);
    assert_eq!(zoomed[0][0], egui::pos2(176.0, 295.0));
    assert_eq!(zoomed[0][0].distance(zoomed[0][1]), 8.0);
    let target = Point::new(30.0, -10.0);
    let mapped = canvas.viewport().map_from_circuit(target);
    let pos = rect.min + egui::vec2(mapped.x as f32, mapped.y as f32);
    assert_eq!(canvas_input::canvas_coordinates(&canvas, rect, pos), target);
    canvas.set_center(1000.0, 0.0);
    assert!(render(&canvas).is_empty());
}

#[test]
fn only_a_move_without_input_can_reuse_the_canvas() {
    let old = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(800.0, 600.0));
    let moved = old.translate(egui::vec2(30.0, 40.0));
    let resized = egui::Rect::from_min_size(moved.min, egui::vec2(900.0, 600.0));
    assert!(canvas_render::window_moved_without_input(
        Some(old),
        Some(moved),
        true
    ));
    assert!(!canvas_render::window_moved_without_input(
        Some(old),
        Some(moved),
        false
    ));
    assert!(!canvas_render::window_moved_without_input(
        Some(old),
        Some(old),
        true
    ));
    assert!(!canvas_render::window_moved_without_input(
        Some(old),
        Some(resized),
        true
    ));
    assert!(!canvas_render::window_moved_without_input(
        None,
        Some(moved),
        true
    ));
}

#[test]
fn shared_gpu_texture_renders_and_survives_resize() {
    let mut context = RenderContext::new();
    let Some(index) = pollster::block_on(context.device(None)) else {
        eprintln!("skipping GPU test: no compatible device");
        return;
    };
    let device = context.devices[index].device.clone();
    let queue = context.devices[index].queue.clone();
    let adapter = context.devices[index].adapter().clone();
    let renderer = Renderer::new(&device, TextureFormat::Rgba8Unorm, None, 1, false);
    let state = RenderState {
        adapter,
        available_adapters: Vec::new(),
        device: device.clone(),
        queue: queue.clone(),
        target_format: TextureFormat::Rgba8Unorm,
        renderer: Arc::new(RwLock::new(renderer)),
    };
    let mut viewer = Viewer::new(
        Canvas::new(),
        state,
        false,
        None,
        crate::AppState::default(),
    )
    .expect("initialize Vello");
    viewer.canvas.set_show_grid(false);
    viewer.canvas.set_view_size(64.0, 64.0);
    let id = viewer
        .draw(64, 64, 1.0, None, None, false)
        .expect("draw first frame");
    let buffer = device.create_buffer(&BufferDescriptor {
        label: Some("cs-egui-test-readback"),
        size: u64::from(readback_stride(64)) * 64,
        usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let texture = &viewer.target.as_ref().unwrap()._texture;
    let image = read_texture(&device, &queue, texture, &buffer, 64, 64).expect("read test texture");
    let color = viewer.palette.canvas;
    assert_eq!(
        image.pixel(0, 0),
        Some([color.r, color.g, color.b, color.a])
    );
    let view = View {
        width: 64,
        height: 64,
        dpr: 1.0,
        logical_width: 64.0,
        logical_height: 64.0,
        center: viewer.canvas.viewport().center(),
        zoom: viewer.canvas.viewport().zoom(),
        show_grid: viewer.canvas.show_grid(),
        show_component_rect: viewer.canvas.show_component_rect(),
    };
    viewer.draw(64, 64, 1.0, Some(view), None, false).unwrap();
    viewer.canvas.scene_mut().add_default_resistor(0.0, 0.0);
    viewer.draw(64, 64, 1.0, Some(view), None, true).unwrap();
    let texture = &viewer.target.as_ref().unwrap()._texture;
    let cached =
        read_texture(&device, &queue, texture, &buffer, 64, 64).expect("read cached texture");
    assert!((0..64).all(|y| (0..64).all(|x| cached.pixel(x, y) == image.pixel(x, y))));
    viewer.canvas.mark_full_dirty();
    viewer.draw(64, 64, 1.0, Some(view), None, true).unwrap();
    let texture = &viewer.target.as_ref().unwrap()._texture;
    let updated =
        read_texture(&device, &queue, texture, &buffer, 64, 64).expect("read updated texture");
    assert!((0..64).any(|y| (0..64).any(|x| updated.pixel(x, y) != image.pixel(x, y))));
    viewer.canvas = Canvas::new();
    viewer.canvas.set_show_grid(false);
    viewer.canvas.set_view_size(64.0, 64.0);
    let preview = viewer.canvas.placement_preview("Resistor").unwrap();
    viewer
        .draw(64, 64, 1.0, None, Some(&preview), false)
        .unwrap();
    let texture = &viewer.target.as_ref().unwrap()._texture;
    let preview_image =
        read_texture(&device, &queue, texture, &buffer, 64, 64).expect("read preview texture");
    let preview_pixels = (0..64)
        .flat_map(|y| (0..64).map(move |x| (x, y)))
        .filter(|&(x, y)| preview_image.pixel(x, y) != image.pixel(x, y))
        .count();
    assert!(preview_pixels > 20, "placement preview was not visible");

    let circuit_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("cs-engine")
        .join("tests")
        .join("fixtures")
        .join("divider.sim1");
    viewer.canvas = Canvas::empty();
    viewer.source = Some(viewer.canvas.to_circ1());
    assert!(
        viewer
            .canvas
            .add_component_at("Resistor", Point::zero())
            .items
    );
    viewer.request_open(circuit_path.clone());
    assert!(matches!(
        viewer.pending_action,
        Some(PendingAction::Open(_))
    ));
    let dialog_ctx = egui::Context::default();
    let dialog_frame = |viewer: &mut Viewer, events| {
        dialog_ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640.0, 480.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| viewer.show_save_dialogs(ctx),
        )
    };
    let click = |pos, pressed| {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    };
    dialog_frame(&mut viewer, vec![]);
    let output = dialog_frame(&mut viewer, vec![]);
    text_position(&output, "Save");
    let unsaved = viewer.canvas.to_circ1();
    viewer.finish_save_as(&dialog_ctx, None);
    assert!(viewer.pending_action.is_some());
    assert_eq!(viewer.canvas.to_circ1(), unsaved);
    assert!(viewer.canvas.is_modified());
    let saved_path = env::temp_dir().join(format!(
        "cs-egui-first-save-{}-{}.circ1",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    viewer.finish_save_as(&dialog_ctx, Some(saved_path.with_extension("invalid")));
    assert!(viewer.save_error.is_some());
    assert!(viewer.pending_action.is_some());
    assert_eq!(viewer.canvas.to_circ1(), unsaved);
    viewer.finish_save_as(&dialog_ctx, Some(saved_path.clone()));
    assert!(saved_path.is_file(), "{:?}", viewer.save_error);
    assert!(viewer.pending_action.is_none());
    assert_eq!(viewer.canvas.file_path(), circuit_path.to_str());
    fs::remove_file(saved_path).unwrap();
    viewer.canvas.set_show_grid(false);
    viewer.canvas.set_project_dir(Some("old-project".into()));
    viewer.request_new();
    assert!(viewer.pending_action.is_none());
    assert!(viewer.canvas.file_path().is_none());
    assert!(viewer.canvas.project_dir().is_none());
    assert!(viewer.canvas.scene().is_empty());
    assert!(!viewer.canvas.show_grid());
    assert!(!viewer.canvas.can_undo());
    assert!(!viewer.canvas.is_modified());
    assert_eq!(
        viewer.source.as_deref(),
        Some(viewer.canvas.to_circ1().as_str())
    );
    viewer.canvas.add_component_at("Resistor", Point::zero());
    let unsaved_new = viewer.canvas.to_circ1();
    viewer.request_new();
    assert!(matches!(viewer.pending_action, Some(PendingAction::New)));
    dialog_frame(&mut viewer, vec![]);
    let output = dialog_frame(&mut viewer, vec![]);
    let cancel_button = text_position(&output, "Cancel");
    dialog_frame(&mut viewer, click(cancel_button, true));
    dialog_frame(&mut viewer, click(cancel_button, false));
    assert!(viewer.pending_action.is_none());
    assert_eq!(viewer.canvas.to_circ1(), unsaved_new);
    viewer.request_new();
    let saved_path = env::temp_dir().join(format!(
        "cs-egui-new-before-reset-{}-{}.circ1",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    viewer.finish_save_as(&dialog_ctx, Some(saved_path.clone()));
    assert!(saved_path.is_file(), "{:?}", viewer.save_error);
    assert!(viewer.pending_action.is_none());
    assert!(viewer.canvas.scene().is_empty());
    assert!(viewer.canvas.file_path().is_none());
    let mut saved = Canvas::empty();
    file_actions::load_circuit(&mut saved, &saved_path).unwrap();
    assert_eq!(saved.scene().items().len(), 1);
    fs::remove_file(saved_path).unwrap();
    viewer.canvas.add_component_at("Resistor", Point::zero());
    viewer.request_new();
    dialog_frame(&mut viewer, vec![]);
    let output = dialog_frame(&mut viewer, vec![]);
    let discard_button = text_position(&output, "Discard");
    dialog_frame(&mut viewer, click(discard_button, true));
    dialog_frame(&mut viewer, click(discard_button, false));
    assert!(viewer.pending_action.is_none());
    assert!(viewer.canvas.scene().is_empty());
    assert!(!viewer.canvas.is_modified());
    viewer.canvas.add_component_at("Resistor", Point::zero());
    let shortcut_path = env::temp_dir().join(format!(
        "cs-egui-shortcut-{}-{}.circ1",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    viewer.save_circuit_as(&shortcut_path).unwrap();
    viewer
        .canvas
        .try_set_prop_text_for("Resistor-1", "Resistance".into(), "2 kΩ".into())
        .unwrap();
    viewer.document_modified = viewer.canvas.is_modified();
    let shortcut_ctx = egui::Context::default();
    let mut egui_frame = eframe::Frame::_new_kittest();
    let shortcut_input = |key| egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(640.0, 480.0),
        )),
        events: vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers {
                ctrl: true,
                command: true,
                ..Default::default()
            },
        }],
        ..Default::default()
    };
    let _ = shortcut_ctx.run(shortcut_input(egui::Key::S), |ctx| {
        eframe::App::update(&mut viewer, ctx, &mut egui_frame);
    });
    assert!(!viewer.canvas.is_modified());
    let mut saved = Canvas::empty();
    file_actions::load_circuit(&mut saved, &shortcut_path).unwrap();
    assert_eq!(
        saved.scene().items()[0]
            .kind
            .get_prop_text("Resistance")
            .as_deref(),
        Some("2 kΩ")
    );
    viewer
        .canvas
        .try_set_prop_text_for("Resistor-1", "Resistance".into(), "3 kΩ".into())
        .unwrap();
    viewer.document_modified = viewer.canvas.is_modified();
    let _ = shortcut_ctx.run(shortcut_input(egui::Key::N), |ctx| {
        eframe::App::update(&mut viewer, ctx, &mut egui_frame);
    });
    assert!(matches!(viewer.pending_action, Some(PendingAction::New)));
    assert_eq!(viewer.canvas.file_path(), shortcut_path.to_str());
    viewer.pending_action = None;
    fs::remove_file(shortcut_path).unwrap();
    viewer.open_file(&circuit_path);
    assert!(viewer.open_error.is_none());
    assert_eq!(viewer.canvas.file_path(), circuit_path.to_str());
    assert!(viewer.fit_on_first_frame);
    let opened = viewer.canvas.to_circ1();
    viewer.import_dialog = Some(ImportDialog {
        path: circuit_path.join("missing"),
        error: None,
    });
    let import_frame = |viewer: &mut Viewer, events| {
        dialog_ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640.0, 480.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| viewer.show_import_dialog(ctx),
        )
    };
    import_frame(&mut viewer, vec![]);
    let output = import_frame(&mut viewer, vec![]);
    let import_button = text_position(&output, "Import");
    import_frame(&mut viewer, click(import_button, true));
    import_frame(&mut viewer, click(import_button, false));
    assert!(viewer.import_dialog.as_ref().unwrap().error.is_some());
    assert_eq!(viewer.canvas.to_circ1(), opened);
    viewer.import_dialog.as_mut().unwrap().path = circuit_path.clone();
    let output = import_frame(&mut viewer, vec![]);
    let import_button = text_position(&output, "Import");
    import_frame(&mut viewer, click(import_button, true));
    import_frame(&mut viewer, click(import_button, false));
    assert!(viewer.import_dialog.is_none());
    assert!(viewer.document_modified);
    assert_eq!(viewer.canvas.scene().items().len(), 10);
    viewer.canvas.undo();
    viewer.document_modified = viewer.canvas.is_modified();
    assert_eq!(viewer.canvas.to_circ1(), opened);
    assert!(!viewer.document_modified);
    viewer.show_properties = true;
    viewer.open_file(&circuit_path.join("missing"));
    assert!(viewer.open_error.is_some());
    assert!(viewer.show_properties);
    assert_eq!(viewer.canvas.to_circ1(), opened);
    assert_eq!(viewer.canvas.file_path(), circuit_path.to_str());
    viewer
        .canvas
        .try_set_prop_text_for("Resistor-2", "Resistance".into(), "2 kΩ".into())
        .unwrap();
    viewer.document_modified = viewer.canvas.is_modified();
    viewer.request_open(circuit_path.join("another"));
    assert!(matches!(
        viewer.pending_action,
        Some(PendingAction::Open(_))
    ));
    assert!(viewer.canvas.is_modified());
    let ctx = egui::Context::default();
    let mut input = egui::RawInput::default();
    input
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .events
        .push(egui::ViewportEvent::Close);
    let output = ctx.run(input, |ctx| viewer.guard_window_close(ctx));
    assert!(matches!(viewer.pending_action, Some(PendingAction::Close)));
    assert!(
        output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .any(|command| matches!(command, egui::ViewportCommand::CancelClose))
    );
    viewer.pending_action = None;
    viewer.canvas.undo();
    viewer.document_modified = viewer.canvas.is_modified();
    assert!(!viewer.document_modified);
    viewer.canvas.zoom_to_fit();
    assert_eq!(
        viewer
            .draw(64, 64, 1.0, None, None, false)
            .expect("draw circuit"),
        id
    );
    let texture = &viewer.target.as_ref().unwrap()._texture;
    let circuit_image =
        read_texture(&device, &queue, texture, &buffer, 64, 64).expect("read circuit texture");
    let changed_pixels = (0..64)
        .flat_map(|y| (0..64).map(move |x| (x, y)))
        .filter(|&(x, y)| circuit_image.pixel(x, y) != image.pixel(x, y))
        .count();
    assert!(changed_pixels > 20, "circuit was not visible");

    viewer.start_simulation(&ctx);
    assert!(!viewer.show_properties);
    let live_view = View {
        width: 64,
        height: 64,
        dpr: 1.0,
        logical_width: 64.0,
        logical_height: 64.0,
        center: viewer.canvas.viewport().center(),
        zoom: viewer.canvas.viewport().zoom(),
        show_grid: viewer.canvas.show_grid(),
        show_component_rect: viewer.canvas.show_component_rect(),
    };
    viewer
        .simulation
        .as_ref()
        .unwrap()
        .set_view(live_view)
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        viewer.poll_simulation(&ctx);
        assert!(
            viewer.simulation_error.is_none(),
            "{:?}",
            viewer.simulation_error
        );
        if viewer
            .simulation_frame
            .as_ref()
            .is_some_and(|frame| frame.view == live_view && frame.simulated_ps > 0)
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for live frame"
        );
        thread::sleep(Duration::from_millis(5));
    }
    viewer.collect_simulation_log();
    assert!(
        viewer
            .simulation_log
            .iter()
            .any(|entry| entry.text.starts_with("Simulation started:"))
    );
    assert_eq!(
        viewer
            .draw(64, 64, 1.0, Some(live_view), None, false)
            .unwrap(),
        id
    );
    let texture = &viewer.target.as_ref().unwrap()._texture;
    let live_image =
        read_texture(&device, &queue, texture, &buffer, 64, 64).expect("read live texture");
    assert!(
        (0..64).any(|y| (0..64).any(|x| live_image.pixel(x, y) != image.pixel(x, y))),
        "live circuit was not visible"
    );
    viewer.simulation_frame.as_mut().unwrap().scene = Scene::new();
    viewer
        .draw(64, 64, 1.0, Some(live_view), None, true)
        .unwrap();
    let texture = &viewer.target.as_ref().unwrap()._texture;
    let cached_live =
        read_texture(&device, &queue, texture, &buffer, 64, 64).expect("read cached frame");
    assert!((0..64).all(|y| (0..64).all(|x| cached_live.pixel(x, y) == live_image.pixel(x, y))));
    viewer.simulation_frame_revision += 1;
    viewer
        .draw(64, 64, 1.0, Some(live_view), None, true)
        .unwrap();
    let texture = &viewer.target.as_ref().unwrap()._texture;
    let next_live =
        read_texture(&device, &queue, texture, &buffer, 64, 64).expect("read next frame");
    assert!((0..64).any(|y| (0..64).any(|x| next_live.pixel(x, y) != live_image.pixel(x, y))));
    let info_ctx = egui::Context::default();
    let mut info_frame = eframe::Frame::_new_kittest();
    let mut draw_info = |viewer: &mut Viewer, events| {
        info_ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 900.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| eframe::App::update(viewer, ctx, &mut info_frame),
        )
    };
    let _ = draw_info(&mut viewer, vec![]);
    let output = draw_info(&mut viewer, vec![]);
    assert!(painted_text(&output).contains(&i18n::tr("Current Flow Animation Speed")));
    let button = text_position(&output, &i18n::tr("Simulation Info"));
    let _ = draw_info(&mut viewer, click(button, true));
    let output = draw_info(&mut viewer, click(button, false));
    assert!(!painted_text(&output).contains(&i18n::tr("Current Flow Animation Speed")));
    let _ = draw_info(&mut viewer, click(button, true));
    let _ = draw_info(&mut viewer, click(button, false));
    let output = draw_info(&mut viewer, vec![]);
    assert!(painted_text(&output).contains(&i18n::tr("Current Flow Animation Speed")));
    let canvas_rect = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Mesh(mesh) if mesh.texture_id == id => Some(mesh.calc_bounds()),
            _ => None,
        })
        .expect("canvas image");
    let pointer = canvas_rect.left_bottom() + egui::vec2(30.0, -30.0);
    let _ = draw_info(&mut viewer, vec![egui::Event::PointerMoved(pointer)]);
    let output = draw_info(&mut viewer, vec![]);
    let position = canvas_input::canvas_coordinates(&viewer.canvas, canvas_rect, pointer);
    assert_eq!(viewer.canvas_cursor, Some(position));
    assert!(painted_text(&output).contains(&format!("X {:.0}  Y {:.0}", position.x, position.y)));
    let _ = draw_info(&mut viewer, vec![egui::Event::PointerGone]);
    let output = draw_info(&mut viewer, vec![]);
    assert!(painted_text(&output).contains(&"X —  Y —".to_owned()));
    thread::sleep(Duration::from_millis(1050));
    let _ = draw_info(&mut viewer, vec![]);
    let output = draw_info(&mut viewer, vec![]);
    let text = painted_text(&output);
    let gui_load = text
        .iter()
        .position(|label| *label == i18n::tr("GUI Load:"))
        .unwrap();
    assert_ne!(text[gui_load + 1], "—");
    viewer.ac_sweep.open = true;
    let _ = draw_info(&mut viewer, vec![]);
    let output = draw_info(&mut viewer, vec![]);
    assert!(painted_text(&output).contains(&i18n::tr("Run Sweep")));
    assert!(painted_text(&output).contains(&i18n::tr(
        "The sweep uses the editor circuit, not live simulation state."
    )));
    viewer.ac_sweep.open = false;
    viewer.dc_sweep.open = true;
    let _ = draw_info(&mut viewer, vec![]);
    let output = draw_info(&mut viewer, vec![]);
    assert!(painted_text(&output).contains(&i18n::tr("Primary Source:")));
    assert!(painted_text(&output).contains(&i18n::tr(
        "The sweep uses the editor circuit, not live simulation state."
    )));
    viewer.dc_sweep.open = false;
    let original_logic = viewer.canvas.circ_settings().animate_logic;
    let original_current = viewer.canvas.circ_settings().animate_curr;
    viewer.set_animations(!original_logic, original_current);
    assert_eq!(viewer.canvas.circ_settings().animate_logic, !original_logic);
    assert!(viewer.document_modified);
    let (sender, receiver) = std::sync::mpsc::channel();
    viewer
        .simulation
        .as_ref()
        .unwrap()
        .inspect(move |canvas| {
            sender
                .send((
                    canvas.circ_settings().animate_logic,
                    canvas.circ_settings().animate_curr,
                ))
                .unwrap();
        })
        .unwrap();
    assert_eq!(
        receiver.recv_timeout(Duration::from_secs(10)).unwrap(),
        (!original_logic, original_current)
    );
    viewer.set_animations(original_logic, original_current);
    viewer.canvas.undo();
    viewer.canvas.undo();
    viewer.document_modified = viewer.canvas.is_modified();
    viewer.open_file(&circuit_path.join("missing"));
    assert!(viewer.open_error.is_some());
    assert!(!viewer.simulation.as_ref().unwrap().is_stopping());
    viewer.request_open(circuit_path.clone());
    assert!(viewer.simulation_frame.is_none());
    assert!(viewer.simulation.as_ref().unwrap().is_stopping());
    let deadline = Instant::now() + Duration::from_secs(10);
    while viewer.simulation.is_some() {
        viewer.poll_simulation(&ctx);
        assert!(Instant::now() < deadline, "timed out stopping worker");
        thread::sleep(Duration::from_millis(5));
    }
    assert!(viewer.simulation_error.is_none());

    viewer.start_simulation(&ctx);
    assert!(viewer.simulation.is_some());
    viewer.request_new();
    assert!(matches!(viewer.pending_action, Some(PendingAction::New)));
    let deadline = Instant::now() + Duration::from_secs(10);
    while viewer.simulation.is_some() {
        viewer.poll_simulation(&ctx);
        assert!(Instant::now() < deadline, "timed out stopping worker");
        thread::sleep(Duration::from_millis(5));
    }
    assert!(viewer.pending_action.is_none());
    assert!(viewer.canvas.scene().is_empty());
    assert!(viewer.canvas.file_path().is_none());

    let mcu_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("cs-engine")
        .join("tests")
        .join("fixtures")
        .join("components")
        .join("AVR")
        .join("AVR")
        .join("register_test.sim1");
    let source = r#"<circuit version="1.0.0">
<item itemtype="Mcu" CircId="mega328-1" saveEepr="true" />
</circuit>"#;
    viewer
        .canvas
        .load_circ1(source, Some(mcu_path.to_string_lossy().into_owned()))
        .unwrap();
    viewer.source = Some(source.into());
    viewer.document_modified = false;
    viewer.start_simulation(&ctx);
    let (sender, receiver) = std::sync::mpsc::channel();
    viewer
        .simulation
        .as_ref()
        .unwrap()
        .inspect(move |canvas| {
            canvas.poke_mcu_eeprom(0, 42);
            sender.send(()).unwrap();
        })
        .unwrap();
    receiver.recv_timeout(Duration::from_secs(10)).unwrap();
    viewer.request_new();
    let deadline = Instant::now() + Duration::from_secs(10);
    while viewer.simulation.is_some() {
        viewer.poll_simulation(&ctx);
        assert!(Instant::now() < deadline, "timed out stopping worker");
        thread::sleep(Duration::from_millis(5));
    }
    assert!(
        viewer.simulation_error.is_none(),
        "{:?}",
        viewer.simulation_error
    );
    assert!(viewer.document_modified);
    assert!(matches!(viewer.pending_action, Some(PendingAction::New)));
    assert_eq!(viewer.canvas.scene().items().len(), 1);
    let mut input = egui::RawInput::default();
    input
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .events
        .push(egui::ViewportEvent::Close);
    let output = ctx.run(input, |ctx| viewer.guard_window_close(ctx));
    assert!(
        output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .any(|command| matches!(command, egui::ViewportCommand::CancelClose))
    );
    assert!(matches!(viewer.pending_action, Some(PendingAction::Close)));
    assert!(!viewer.allow_close);

    assert_eq!(
        viewer
            .draw(32, 32, 1.0, None, None, false)
            .expect("draw resized frame"),
        id
    );
    assert!(viewer.draw(0, 32, 1.0, None, None, false).is_err());
    assert!(viewer.render_state.renderer.read().texture(&id).is_some());
    let state = viewer.render_state.clone();
    drop(viewer);
    assert!(state.renderer.read().texture(&id).is_none());
}
