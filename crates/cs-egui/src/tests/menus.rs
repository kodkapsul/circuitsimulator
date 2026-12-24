use super::*;

#[test]
fn main_menu_dispatches_available_actions_and_blocks_editing_while_running() {
    fn frame(
        ctx: &egui::Context,
        state: &MainMenuState,
        events: Vec<egui::Event>,
    ) -> (egui::FullOutput, Option<MainMenuAction>) {
        let mut action = None;
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640.0, 480.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::TopBottomPanel::top("test_menu").show(ctx, |ui| {
                    action = main_menu::show(ui, state);
                });
            },
        );
        (output, action)
    }
    fn click(ctx: &egui::Context, state: &MainMenuState, label: &str) -> Option<MainMenuAction> {
        let (output, _) = frame(ctx, state, vec![]);
        let pos = text_position(&output, label);
        let pointer = |pressed| {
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
        frame(ctx, state, pointer(true));
        frame(ctx, state, pointer(false)).1
    }

    let ctx = egui::Context::default();
    let mut state = MainMenuState {
        can_open: true,
        can_edit: true,
        can_save: true,
        has_document: true,
        has_item: true,
        has_selection: true,
        can_undo: true,
        ..Default::default()
    };
    assert_eq!(click(&ctx, &state, "File"), None);
    assert_eq!(
        click(&ctx, &state, "New Circuit"),
        Some(MainMenuAction::File(FileAction::New))
    );
    assert_eq!(click(&ctx, &state, "File"), None);
    assert_eq!(
        click(&ctx, &state, "Save As..."),
        Some(MainMenuAction::File(FileAction::SaveAs))
    );
    assert_eq!(click(&ctx, &state, "File"), None);
    assert_eq!(
        click(&ctx, &state, "Save Circuit as Image..."),
        Some(MainMenuAction::ExportImage)
    );
    assert_eq!(click(&ctx, &state, "File"), None);
    assert_eq!(
        click(&ctx, &state, "Settings..."),
        Some(MainMenuAction::AppSettings)
    );
    assert_eq!(click(&ctx, &state, "Edit"), None);
    assert_eq!(
        click(&ctx, &state, "Copy"),
        Some(MainMenuAction::Edit(EditorCommand::Copy))
    );
    assert_eq!(click(&ctx, &state, "Simulation"), None);
    assert_eq!(
        click(&ctx, &state, "Circuit Settings..."),
        Some(MainMenuAction::CircuitSettings)
    );
    assert_eq!(click(&ctx, &state, "Simulation"), None);
    assert_eq!(
        click(&ctx, &state, "AC Sweep..."),
        Some(MainMenuAction::AcSweep)
    );
    assert_eq!(click(&ctx, &state, "Simulation"), None);
    assert_eq!(
        click(&ctx, &state, "DC Parameter Sweep..."),
        Some(MainMenuAction::DcSweep)
    );
    assert_eq!(click(&ctx, &state, "Simulation"), None);
    assert_eq!(
        click(&ctx, &state, &i18n::tr("Animate Logic")),
        Some(MainMenuAction::ToggleAnimateLogic)
    );
    state.running = true;
    state.started = true;
    state.can_edit = false;
    assert_eq!(click(&ctx, &state, "File"), None);
    assert_eq!(
        click(&ctx, &state, "New Circuit"),
        Some(MainMenuAction::File(FileAction::New))
    );
    state.can_open = false;
    assert_eq!(click(&ctx, &state, "File"), None);
    assert_eq!(click(&ctx, &state, "New Circuit"), None);
    state.can_open = true;
    assert_eq!(click(&ctx, &state, "Save Circuit as Image..."), None);
    assert_eq!(click(&ctx, &state, "Edit"), None);
    assert_eq!(click(&ctx, &state, "Paste"), None);
    assert_eq!(click(&ctx, &state, "Simulation"), None);
    assert_eq!(click(&ctx, &state, "Circuit Settings..."), None);
    assert_eq!(
        click(&ctx, &state, "AC Sweep..."),
        Some(MainMenuAction::AcSweep)
    );
    assert_eq!(click(&ctx, &state, "Simulation"), None);
    assert_eq!(
        click(&ctx, &state, &i18n::tr("Animate Current Flow")),
        Some(MainMenuAction::ToggleAnimateCurrent)
    );
    assert_eq!(click(&ctx, &state, "Simulation"), None);
    assert_eq!(
        click(&ctx, &state, "Pause"),
        Some(MainMenuAction::PauseResume)
    );
    state.stopping = true;
    assert_eq!(click(&ctx, &state, "Simulation"), None);
    assert_eq!(click(&ctx, &state, "Stop"), None);
    state.running = false;
    state.stopping = false;
    state.can_edit = true;
    assert_eq!(click(&ctx, &state, "Run"), Some(MainMenuAction::Start));
    assert_eq!(click(&ctx, &state, "View"), None);
    assert_eq!(
        click(&ctx, &state, "Show Grid"),
        Some(MainMenuAction::ToggleGrid)
    );
}

#[test]
fn file_shortcuts_respect_focus_modifiers_and_menu_state() {
    fn shortcut(
        state: &MainMenuState,
        key: egui::Key,
        modifiers: egui::Modifiers,
        repeat: bool,
        focus: Option<bool>,
    ) -> Option<FileAction> {
        let ctx = egui::Context::default();
        let mut action = None;
        let mut text = String::new();
        if repeat {
            let _ = ctx.run(
                egui::RawInput {
                    events: vec![egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers,
                    }],
                    ..Default::default()
                },
                |_| {},
            );
        }
        let _ = ctx.run(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat,
                    modifiers,
                }],
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let text_response = ui.text_edit_singleline(&mut text);
                    let canvas =
                        ui.allocate_response(egui::vec2(100.0, 100.0), egui::Sense::click());
                    match focus {
                        Some(true) => canvas.request_focus(),
                        Some(false) => text_response.request_focus(),
                        None => {}
                    }
                    action = main_menu::file_shortcut(ctx, canvas.has_focus(), state);
                });
            },
        );
        action
    }

    let mut state = MainMenuState {
        can_open: true,
        can_edit: true,
        can_save: true,
        has_document: true,
        ..Default::default()
    };
    let command = egui::Modifiers {
        ctrl: true,
        command: true,
        ..Default::default()
    };
    let shift = egui::Modifiers {
        shift: true,
        ..command
    };
    assert_eq!(
        shortcut(&state, egui::Key::N, command, false, Some(true)),
        Some(FileAction::New)
    );
    assert_eq!(
        shortcut(&state, egui::Key::O, command, false, None),
        Some(FileAction::Open)
    );
    assert_eq!(
        shortcut(&state, egui::Key::S, command, false, None),
        Some(FileAction::Save)
    );
    assert_eq!(
        shortcut(&state, egui::Key::S, shift, false, None),
        Some(FileAction::SaveAs)
    );
    assert_eq!(
        shortcut(&state, egui::Key::S, command, false, Some(false)),
        None
    );
    assert_eq!(shortcut(&state, egui::Key::S, command, true, None), None);
    assert_eq!(shortcut(&state, egui::Key::N, shift, false, None), None);
    assert_eq!(
        shortcut(
            &state,
            egui::Key::S,
            egui::Modifiers {
                alt: true,
                ..command
            },
            false,
            None
        ),
        None
    );
    state.can_edit = false;
    state.can_save = false;
    assert_eq!(
        shortcut(&state, egui::Key::N, command, false, None),
        Some(FileAction::New)
    );
    assert_eq!(shortcut(&state, egui::Key::S, command, false, None), None);
    assert_eq!(shortcut(&state, egui::Key::S, shift, false, None), None);
    state.can_open = false;
    assert_eq!(shortcut(&state, egui::Key::N, command, false, None), None);
    assert_eq!(shortcut(&state, egui::Key::O, command, false, None), None);
}

#[test]
fn main_menu_clipboard_uses_canvas_command_and_last_position() {
    fn frame(
        ctx: &egui::Context,
        canvas: &mut Canvas,
        clipboard: &mut Option<String>,
        enabled: bool,
        command: Option<EditorCommand>,
        events: Vec<egui::Event>,
    ) -> (egui::FullOutput, EditorCommandResult) {
        let mut result = EditorCommandResult::default();
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640.0, 480.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let size = ui.available_size();
                    canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                    let (_, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                    result = editor_menu::handle(
                        canvas, ui, &response, enabled, enabled, clipboard, command,
                    );
                });
            },
        );
        (output, result)
    }

    let ctx = egui::Context::default();
    let mut canvas = Canvas::empty();
    canvas.scene_mut().add_default_resistor(80.0, 0.0);
    canvas.scene_mut().select_only(0);
    let mut clipboard = None;
    let (_, result) = frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        false,
        Some(EditorCommand::Copy),
        vec![],
    );
    assert!(!result.attempted);
    assert!(clipboard.is_none());
    frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        Some(EditorCommand::Copy),
        vec![],
    );
    let copied = clipboard.clone().unwrap();
    let (output, _) = frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        Some(EditorCommand::RequestPaste),
        vec![],
    );
    assert!(output.viewport_output.values().any(|viewport| {
        viewport
            .commands
            .iter()
            .any(|command| matches!(command, egui::ViewportCommand::RequestPaste))
    }));
    let (_, result) = frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        None,
        vec![egui::Event::Paste(copied)],
    );
    assert!(result.changed);
    assert_eq!(canvas.scene().items().len(), 2);
    let pasted = canvas
        .scene()
        .items()
        .iter()
        .find(|item| item.selected)
        .unwrap();
    assert_eq!(pasted.position(), Point::zero());
    canvas.undo();
    assert_eq!(canvas.scene().items().len(), 1);
}

#[test]
fn context_menu_and_shortcuts_edit_the_target_only_when_enabled() {
    fn frame(
        ctx: &egui::Context,
        canvas: &mut Canvas,
        clipboard: &mut Option<String>,
        enabled: bool,
        time: f64,
        events: Vec<egui::Event>,
    ) -> (egui::FullOutput, egui::Rect, EditorCommandResult) {
        let mut rect = egui::Rect::NOTHING;
        let mut result = EditorCommandResult::default();
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640.0, 400.0),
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
                    result = editor_menu::handle(
                        canvas, ui, &response, enabled, enabled, clipboard, None,
                    );
                });
            },
        );
        (output, rect, result)
    }
    fn click(pos: egui::Pos2, button: egui::PointerButton, pressed: bool) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }
    fn key(key: egui::Key, shift: bool) -> Vec<egui::Event> {
        vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers {
                ctrl: true,
                command: true,
                shift,
                ..Default::default()
            },
        }]
    }

    let ctx = egui::Context::default();
    let mut canvas = Canvas::empty();
    canvas.scene_mut().add_default_resistor(-80.0, 0.0);
    canvas.scene_mut().add_default_resistor(80.0, 0.0);
    canvas.scene_mut().select_only(0);
    canvas.mark_saved();
    let original = canvas.to_circ1();
    let mut clipboard = None;
    let (_, rect, _) = frame(&ctx, &mut canvas, &mut clipboard, true, 0.0, vec![]);
    let mapped = canvas.viewport().map_from_circuit(Point::new(80.0, 0.0));
    let pos = rect.min + egui::vec2(mapped.x as f32, mapped.y as f32);
    frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        0.1,
        click(pos, egui::PointerButton::Secondary, true),
    );
    frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        0.2,
        click(pos, egui::PointerButton::Secondary, false),
    );
    assert!(canvas.scene().item_by_id("Resistor-2").unwrap().selected);
    assert!(!canvas.scene().item_by_id("Resistor-1").unwrap().selected);
    let (output, _, _) = frame(&ctx, &mut canvas, &mut clipboard, true, 0.21, vec![]);
    let rotate = text_position(&output, "Rotate 180");
    frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        0.3,
        click(rotate, egui::PointerButton::Primary, true),
    );
    let (_, _, result) = frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        0.4,
        click(rotate, egui::PointerButton::Primary, false),
    );
    assert!(result.changed);
    assert_eq!(
        canvas.scene().item_by_id("Resistor-2").unwrap().rotation,
        180.0
    );
    assert_eq!(
        canvas.scene().item_by_id("Resistor-1").unwrap().rotation,
        0.0
    );
    canvas.undo();
    assert_eq!(canvas.to_circ1(), original);

    let (_, _, result) = frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        false,
        0.5,
        key(egui::Key::R, false),
    );
    assert!(!result.changed);
    assert_eq!(canvas.to_circ1(), original);
    let (_, _, result) = frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        0.6,
        key(egui::Key::R, false),
    );
    assert!(result.changed);
    assert_eq!(
        canvas.scene().item_by_id("Resistor-2").unwrap().rotation,
        90.0
    );
    let (_, _, result) = frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        0.7,
        key(egui::Key::R, true),
    );
    assert!(result.changed);
    assert_eq!(
        canvas.scene().item_by_id("Resistor-2").unwrap().rotation,
        0.0
    );
    frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        0.8,
        key(egui::Key::L, false),
    );
    assert_eq!(canvas.scene().item_by_id("Resistor-2").unwrap().hflip, -1);
    frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        0.9,
        key(egui::Key::L, true),
    );
    assert_eq!(canvas.scene().item_by_id("Resistor-2").unwrap().vflip, -1);
    let (_, _, result) = frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        1.0,
        key(egui::Key::E, false),
    );
    assert!(result.properties);

    frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        1.1,
        vec![egui::Event::Copy],
    );
    let copied = clipboard.clone().expect("copied selection");
    let paste_pos = rect.min + egui::vec2(450.0, 250.0);
    let (_, _, result) = frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        1.2,
        vec![
            egui::Event::PointerMoved(paste_pos),
            egui::Event::Paste(copied),
        ],
    );
    assert!(result.changed);
    assert_eq!(canvas.scene().items().len(), 3);
    canvas.undo();
    let (_, _, result) = frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        1.3,
        vec![egui::Event::Cut],
    );
    assert!(result.removed);
    assert_eq!(canvas.scene().items().len(), 1);
    let copied = clipboard.clone().unwrap();
    let (_, _, result) = frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        false,
        1.4,
        vec![egui::Event::Paste(copied.clone())],
    );
    assert!(!result.changed);
    assert_eq!(canvas.scene().items().len(), 1);
    let (_, _, result) = frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        1.5,
        vec![egui::Event::Paste("unrelated clipboard".into())],
    );
    assert!(!result.changed);
    assert!(result.error.is_some());
    let (_, _, result) = frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        1.6,
        vec![egui::Event::Paste(copied)],
    );
    assert!(result.changed);
    assert_eq!(canvas.scene().items().len(), 2);
    canvas.undo();
    canvas.undo();
    assert_eq!(canvas.scene().items().len(), 2);

    let start = canvas.scene().pin_scene("Resistor-1-rPin").unwrap();
    let end = canvas.scene().pin_scene("Resistor-2-lPin").unwrap();
    canvas
        .scene_mut()
        .connect_pins("Resistor-1-rPin", start, "Resistor-2-lPin", end);
    let mapped = canvas.viewport().map_from_circuit(Point::zero());
    let wire = rect.min + egui::vec2(mapped.x as f32, mapped.y as f32);
    frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        2.0,
        click(wire, egui::PointerButton::Secondary, true),
    );
    frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        2.1,
        click(wire, egui::PointerButton::Secondary, false),
    );
    assert!(canvas.scene().wires()[0].selected);
    assert!(!canvas.scene().items().iter().any(|item| item.selected));
    let before = canvas.to_circ1();
    let (_, _, result) = frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        false,
        2.2,
        vec![egui::Event::Cut],
    );
    assert!(!result.changed);
    assert_eq!(canvas.to_circ1(), before);
    frame(&ctx, &mut canvas, &mut clipboard, true, 2.3, vec![]);
    let empty = rect.min + egui::vec2(80.0, 60.0);
    let expected = canvas.viewport().map_to_circuit(Point::new(80.0, 60.0));
    frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        2.4,
        click(empty, egui::PointerButton::Secondary, true),
    );
    frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        2.5,
        click(empty, egui::PointerButton::Secondary, false),
    );
    assert!(!canvas.scene().any_selected());
    let external_clipboard = clipboard.take().unwrap();
    let (output, _, _) = frame(&ctx, &mut canvas, &mut clipboard, true, 2.6, vec![]);
    text_position(&output, "Undo");
    text_position(&output, "Redo");
    let paste = text_position(&output, "Paste");
    frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        2.7,
        click(paste, egui::PointerButton::Primary, true),
    );
    let (output, _, result) = frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        2.8,
        click(paste, egui::PointerButton::Primary, false),
    );
    assert!(!result.changed);
    assert!(output.viewport_output.values().any(|viewport| {
        viewport
            .commands
            .iter()
            .any(|command| matches!(command, egui::ViewportCommand::RequestPaste))
    }));
    let (_, _, result) = frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        2.85,
        vec![egui::Event::Paste(external_clipboard.clone())],
    );
    assert!(result.changed);
    assert_eq!(canvas.scene().items().len(), 3);
    let pasted = canvas
        .scene()
        .items()
        .iter()
        .find(|item| item.selected)
        .unwrap();
    assert!((pasted.x - expected.x).abs() <= 4.0);
    assert!((pasted.y - expected.y).abs() <= 4.0);
    let (_, _, result) = frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        2.9,
        key(egui::Key::Z, false),
    );
    assert!(result.changed);
    assert_eq!(canvas.to_circ1(), before);
    assert!(!canvas.scene().any_selected());
    let (_, _, result) = frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        false,
        3.0,
        key(egui::Key::Y, false),
    );
    assert!(!result.changed);
    assert_eq!(canvas.to_circ1(), before);
    let (_, _, result) = frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        3.1,
        key(egui::Key::Y, false),
    );
    assert!(result.changed);
    assert_eq!(canvas.scene().items().len(), 3);
    let other_empty = rect.min + egui::vec2(180.0, 60.0);
    frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        3.2,
        click(other_empty, egui::PointerButton::Secondary, true),
    );
    frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        3.3,
        click(other_empty, egui::PointerButton::Secondary, false),
    );
    let (output, _, _) = frame(&ctx, &mut canvas, &mut clipboard, true, 3.4, vec![]);
    let import = text_position(&output, "Import Circuit");
    frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        3.5,
        click(import, egui::PointerButton::Primary, true),
    );
    let (_, _, result) = frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        3.6,
        click(import, egui::PointerButton::Primary, false),
    );
    assert!(result.import);

    frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        3.7,
        click(other_empty, egui::PointerButton::Secondary, true),
    );
    frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        3.8,
        click(other_empty, egui::PointerButton::Secondary, false),
    );
    let (output, _, _) = frame(&ctx, &mut canvas, &mut clipboard, true, 3.9, vec![]);
    let export = text_position(&output, "Save Circuit as Image...");
    frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        3.91,
        click(export, egui::PointerButton::Primary, true),
    );
    let (_, _, result) = frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        3.92,
        click(export, egui::PointerButton::Primary, false),
    );
    assert!(result.export_image);
    frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        3.93,
        click(other_empty, egui::PointerButton::Secondary, true),
    );
    frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        3.94,
        click(other_empty, egui::PointerButton::Secondary, false),
    );
    let (output, _, _) = frame(&ctx, &mut canvas, &mut clipboard, true, 3.95, vec![]);
    let paste = text_position(&output, "Paste");
    frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        4.0,
        click(paste, egui::PointerButton::Primary, true),
    );
    frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        4.1,
        click(paste, egui::PointerButton::Primary, false),
    );
    frame(&ctx, &mut canvas, &mut clipboard, true, 4.2, vec![]);
    let later_pos = rect.min + egui::vec2(400.0, 150.0);
    let expected = canvas.viewport().map_to_circuit(Point::new(400.0, 150.0));
    let (_, _, result) = frame(
        &ctx,
        &mut canvas,
        &mut clipboard,
        true,
        4.3,
        vec![
            egui::Event::PointerMoved(later_pos),
            egui::Event::Paste(external_clipboard),
        ],
    );
    assert!(result.changed);
    let pasted = canvas
        .scene()
        .items()
        .iter()
        .find(|item| item.selected)
        .unwrap();
    assert!((pasted.x - expected.x).abs() <= 4.0);
    assert!((pasted.y - expected.y).abs() <= 4.0);
}

#[test]
fn mcu_context_menu_targets_files_main_device_and_runtime_monitor() {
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
<item itemtype="Mcu" CircId="mega328-1" Pos="-120,0" />
<item itemtype="Mcu" CircId="mega328-2" Pos="120,0" />
</circuit>"#,
            Some(fixture.to_string_lossy().into_owned()),
        )
        .unwrap();
    let ctx = egui::Context::default();
    let mut clipboard = None;
    let mut frame = |canvas: &mut Canvas, enabled, events| {
        let mut action = EditorCommandResult::default();
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 700.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let size = ui.available_size();
                    canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                    let (_, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                    action = editor_menu::handle(
                        canvas,
                        ui,
                        &response,
                        enabled,
                        true,
                        &mut clipboard,
                        None,
                    );
                });
            },
        );
        (output, action)
    };
    frame(&mut canvas, true, vec![]);
    canvas.zoom_to_fit();
    let body = canvas
        .scene()
        .item_by_id("mega328-2")
        .unwrap()
        .hit_rect()
        .center();
    let mapped = canvas.viewport().map_from_circuit(body);
    let pos = egui::pos2(8.0 + mapped.x as f32, 8.0 + mapped.y as f32);
    let click = |pos, button, pressed| {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    };
    frame(
        &mut canvas,
        true,
        click(pos, egui::PointerButton::Secondary, true),
    );
    frame(
        &mut canvas,
        true,
        click(pos, egui::PointerButton::Secondary, false),
    );
    assert_eq!(
        canvas.single_selected_item_uid(),
        Some("mega328-2"),
        "hit: {:?}, pos: {:?}",
        canvas.scene().hit_top(body),
        pos
    );
    let (output, _) = frame(&mut canvas, true, vec![]);
    let load = text_position(&output, "Load Firmware");
    text_position(&output, "Reload Firmware");
    text_position(&output, "Load EEPROM data from file");
    text_position(&output, "Save EEPROM data to file");
    frame(
        &mut canvas,
        true,
        click(load, egui::PointerButton::Primary, true),
    );
    let (_, action) = frame(
        &mut canvas,
        true,
        click(load, egui::PointerButton::Primary, false),
    );
    let (uid, action) = action.mcu_file.expect("MCU action");
    assert_eq!(uid, "mega328-2");
    assert!(matches!(action, McuFileAction::LoadFirmware));
    frame(&mut canvas, true, vec![]);
    frame(
        &mut canvas,
        true,
        click(pos, egui::PointerButton::Secondary, true),
    );
    frame(
        &mut canvas,
        true,
        click(pos, egui::PointerButton::Secondary, false),
    );
    let (output, _) = frame(&mut canvas, true, vec![]);
    let save = text_position(&output, "Save EEPROM data to file");
    frame(
        &mut canvas,
        true,
        click(save, egui::PointerButton::Primary, true),
    );
    let (_, action) = frame(
        &mut canvas,
        true,
        click(save, egui::PointerButton::Primary, false),
    );
    let (uid, action) = action.mcu_file.expect("MCU EEPROM save action");
    assert_eq!(uid, "mega328-2");
    assert!(matches!(action, McuFileAction::SaveEeprom));
    frame(
        &mut canvas,
        true,
        click(pos, egui::PointerButton::Secondary, true),
    );
    frame(
        &mut canvas,
        true,
        click(pos, egui::PointerButton::Secondary, false),
    );
    frame(&mut canvas, true, vec![]);
    frame(
        &mut canvas,
        false,
        click(load, egui::PointerButton::Primary, true),
    );
    let (_, action) = frame(
        &mut canvas,
        false,
        click(load, egui::PointerButton::Primary, false),
    );
    assert!(action.mcu_file.is_none());
    assert!(action.main_mcu.is_none());
    frame(
        &mut canvas,
        false,
        click(pos, egui::PointerButton::Secondary, true),
    );
    frame(
        &mut canvas,
        false,
        click(pos, egui::PointerButton::Secondary, false),
    );
    let (output, _) = frame(&mut canvas, false, vec![]);
    let submenu = text_position(&output, "Open Monitor");
    frame(
        &mut canvas,
        false,
        click(submenu, egui::PointerButton::Primary, true),
    );
    frame(
        &mut canvas,
        false,
        click(submenu, egui::PointerButton::Primary, false),
    );
    let (output, _) = frame(&mut canvas, false, vec![]);
    text_position(&output, "USART0");
    text_position(&output, "TWI");
    let spi = text_position(&output, "SPI");
    frame(
        &mut canvas,
        false,
        click(spi, egui::PointerButton::Primary, true),
    );
    let (_, action) = frame(
        &mut canvas,
        false,
        click(spi, egui::PointerButton::Primary, false),
    );
    let expected = peripheral_monitor::ports_for(&canvas, "mega328-2")
        .into_iter()
        .find(|port| port.name == "SPI");
    assert_eq!(action.peripheral_monitor, expected);
    assert!(!action.changed);
    frame(&mut canvas, false, vec![]);
    frame(
        &mut canvas,
        false,
        click(pos, egui::PointerButton::Secondary, true),
    );
    frame(
        &mut canvas,
        false,
        click(pos, egui::PointerButton::Secondary, false),
    );
    let (output, _) = frame(&mut canvas, false, vec![]);
    let monitor = text_position(&output, "Open MCU monitor");
    let main = text_position(&output, "Main MCU");
    frame(
        &mut canvas,
        false,
        click(main, egui::PointerButton::Primary, true),
    );
    let (_, action) = frame(
        &mut canvas,
        false,
        click(main, egui::PointerButton::Primary, false),
    );
    assert!(action.main_mcu.is_none());
    frame(
        &mut canvas,
        false,
        click(monitor, egui::PointerButton::Primary, true),
    );
    let (_, action) = frame(
        &mut canvas,
        false,
        click(monitor, egui::PointerButton::Primary, false),
    );
    assert_eq!(action.mcu_monitor.as_deref(), Some("mega328-2"));
    assert!(!action.changed);
    frame(
        &mut canvas,
        true,
        click(pos, egui::PointerButton::Secondary, true),
    );
    frame(
        &mut canvas,
        true,
        click(pos, egui::PointerButton::Secondary, false),
    );
    let (output, _) = frame(&mut canvas, true, vec![]);
    let main = text_position(&output, "Main MCU");
    frame(
        &mut canvas,
        true,
        click(main, egui::PointerButton::Primary, true),
    );
    let (_, action) = frame(
        &mut canvas,
        true,
        click(main, egui::PointerButton::Primary, false),
    );
    assert_eq!(main_mcu_uid(&canvas), Some("mega328-1"));
    canvas.set_active_device_id(action.main_mcu);
    assert_eq!(main_mcu_uid(&canvas), Some("mega328-2"));
    canvas.scene_mut().items_mut()[0].selected = true;
    frame(
        &mut canvas,
        true,
        click(pos, egui::PointerButton::Secondary, true),
    );
    frame(
        &mut canvas,
        true,
        click(pos, egui::PointerButton::Secondary, false),
    );
    let (output, _) = frame(&mut canvas, true, vec![]);
    let text = painted_text(&output);
    assert!(
        !text
            .iter()
            .any(|text| text == "Main MCU" || text == "Open MCU monitor")
    );
}

#[test]
fn component_memory_context_menu_allows_live_view_but_not_loading() {
    let mut canvas = Canvas::empty();
    let uid = canvas.scene_mut().add_memory(0.0, 0.0);
    let ctx = egui::Context::default();
    let mut clipboard = None;
    let mut frame = |canvas: &mut Canvas, enabled, events| {
        let mut action = EditorCommandResult::default();
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 700.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let size = ui.available_size();
                    canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                    let (_, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                    action = editor_menu::handle(
                        canvas,
                        ui,
                        &response,
                        enabled,
                        true,
                        &mut clipboard,
                        None,
                    );
                });
            },
        );
        (output, action)
    };
    frame(&mut canvas, false, vec![]);
    let body = canvas.scene().item_by_id(&uid).unwrap().hit_rect().center();
    let mapped = canvas.viewport().map_from_circuit(body);
    let pos = egui::pos2(8.0 + mapped.x as f32, 8.0 + mapped.y as f32);
    let click = |pos, button, pressed| {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    };
    frame(
        &mut canvas,
        false,
        click(pos, egui::PointerButton::Secondary, true),
    );
    frame(
        &mut canvas,
        false,
        click(pos, egui::PointerButton::Secondary, false),
    );
    let (output, _) = frame(&mut canvas, false, vec![]);
    let load = text_position(&output, "Load data...");
    let open = text_position(&output, "Show Memory Table");
    text_position(&output, "Save data...");
    frame(
        &mut canvas,
        false,
        click(load, egui::PointerButton::Primary, true),
    );
    let (_, action) = frame(
        &mut canvas,
        false,
        click(load, egui::PointerButton::Primary, false),
    );
    assert!(action.memory.is_none());
    frame(
        &mut canvas,
        false,
        click(open, egui::PointerButton::Primary, true),
    );
    let (_, action) = frame(
        &mut canvas,
        false,
        click(open, egui::PointerButton::Primary, false),
    );
    assert!(matches!(action.memory, Some((target, MemoryAction::Open)) if target == uid));
}

#[test]
fn image_context_menu_allows_export_but_not_loading_during_simulation() {
    let mut canvas = Canvas::empty();
    let uid = canvas.scene_mut().add_shape("Image", 0.0, 0.0);
    if let Part::Shape(shape) = &mut canvas.scene_mut().item_by_id_mut(&uid).unwrap().kind {
        shape.image_pixmap = Some(Arc::new(ImageBuf::filled(1, 1, [1, 2, 3, 255]).unwrap()));
    }
    let ctx = egui::Context::default();
    let mut clipboard = None;
    let mut frame = |canvas: &mut Canvas, events| {
        let mut action = EditorCommandResult::default();
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 700.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let size = ui.available_size();
                    canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                    let (_, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                    action = editor_menu::handle(
                        canvas,
                        ui,
                        &response,
                        false,
                        true,
                        &mut clipboard,
                        None,
                    );
                });
            },
        );
        (output, action)
    };
    frame(&mut canvas, vec![]);
    let center = canvas.scene().item_by_id(&uid).unwrap().hit_rect().center();
    let point = canvas.viewport().map_from_circuit(center);
    let pos = egui::pos2(8.0 + point.x as f32, 8.0 + point.y as f32);
    let click = |pos, button, pressed| {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    };
    frame(
        &mut canvas,
        click(pos, egui::PointerButton::Secondary, true),
    );
    frame(
        &mut canvas,
        click(pos, egui::PointerButton::Secondary, false),
    );
    let (output, _) = frame(&mut canvas, vec![]);
    let load = text_position(&output, "Load Image...");
    let save = text_position(&output, "Save Image...");
    frame(&mut canvas, click(load, egui::PointerButton::Primary, true));
    let (_, action) = frame(
        &mut canvas,
        click(load, egui::PointerButton::Primary, false),
    );
    assert!(action.media.is_none());
    frame(&mut canvas, click(save, egui::PointerButton::Primary, true));
    let (_, action) = frame(
        &mut canvas,
        click(save, egui::PointerButton::Primary, false),
    );
    assert!(matches!(action.media, Some((target, MediaAction::SaveImage)) if target == uid));
}

#[test]
fn inversion_menu_targets_clicked_pin_and_respects_editing_lock() {
    let mut canvas = Canvas::empty();
    canvas.add_component_at("AndGate", Point::zero());
    let pin = format!("{}-in0", canvas.scene().items()[0].id);
    let ctx = egui::Context::default();
    let mut clipboard = None;
    let mut frame = |canvas: &mut Canvas, enabled, events| {
        let mut action = EditorCommandResult::default();
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 700.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let size = ui.available_size();
                    canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                    let (_, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                    action = editor_menu::handle(
                        canvas,
                        ui,
                        &response,
                        enabled,
                        true,
                        &mut clipboard,
                        None,
                    );
                });
            },
        );
        (output, action)
    };
    frame(&mut canvas, false, vec![]);
    let point = canvas.scene().pin_scene(&pin).unwrap();
    let point = canvas.viewport().map_from_circuit(point);
    let pos = egui::pos2(8.0 + point.x as f32, 8.0 + point.y as f32);
    let click = |pos, button, pressed| {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    };
    frame(
        &mut canvas,
        false,
        click(pos, egui::PointerButton::Secondary, true),
    );
    frame(
        &mut canvas,
        false,
        click(pos, egui::PointerButton::Secondary, false),
    );
    let (output, _) = frame(&mut canvas, false, vec![]);
    let menu = text_position(&output, "Invert Pin");
    frame(
        &mut canvas,
        false,
        click(menu, egui::PointerButton::Primary, true),
    );
    let (_, action) = frame(
        &mut canvas,
        false,
        click(menu, egui::PointerButton::Primary, false),
    );
    assert!(!action.changed);
    assert!(!canvas.is_pin_inverted(&pin));
    let (output, _) = frame(&mut canvas, true, vec![]);
    let menu = text_position(&output, "Invert Pin");
    frame(
        &mut canvas,
        true,
        click(menu, egui::PointerButton::Primary, true),
    );
    let (_, action) = frame(
        &mut canvas,
        true,
        click(menu, egui::PointerButton::Primary, false),
    );
    assert!(action.changed);
    assert!(canvas.is_pin_inverted(&pin));
    assert!(!canvas.is_pin_inverted(&pin.replace("in0", "in1")));
}

#[test]
fn package_pin_menu_targets_clicked_pin_and_disables_editing_when_running() {
    let mut canvas = Canvas::empty();
    let uid = canvas.scene_mut().add_subpackage(0.0, 0.0);
    canvas.generate_package_pins(&uid, 4, 4, 0, 0, "pin-", 1, true);
    let ctx = egui::Context::default();
    let mut clipboard = None;
    let mut frame = |canvas: &mut Canvas, enabled, events| {
        let mut action = EditorCommandResult::default();
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 700.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let size = ui.available_size();
                    canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                    let (_, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                    action = editor_menu::handle(
                        canvas,
                        ui,
                        &response,
                        enabled,
                        true,
                        &mut clipboard,
                        None,
                    );
                });
            },
        );
        (output, action)
    };
    frame(&mut canvas, false, vec![]);
    let point = canvas.scene().pin_scene(&format!("{uid}-pin-1")).unwrap();
    let point = canvas.viewport().map_from_circuit(point);
    let pos = egui::pos2(8.0 + point.x as f32, 8.0 + point.y as f32);
    let click = |pos, button, pressed| {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    };
    frame(
        &mut canvas,
        false,
        click(pos, egui::PointerButton::Secondary, true),
    );
    frame(
        &mut canvas,
        false,
        click(pos, egui::PointerButton::Secondary, false),
    );
    let (output, _) = frame(&mut canvas, false, vec![]);
    let edit = text_position(&output, "Edit Pin...");
    frame(
        &mut canvas,
        false,
        click(edit, egui::PointerButton::Primary, true),
    );
    let (_, action) = frame(
        &mut canvas,
        false,
        click(edit, egui::PointerButton::Primary, false),
    );
    assert!(action.edit_package_pin.is_none());
    let (output, _) = frame(&mut canvas, true, vec![]);
    let edit = text_position(&output, "Edit Pin...");
    frame(
        &mut canvas,
        true,
        click(edit, egui::PointerButton::Primary, true),
    );
    let (_, action) = frame(
        &mut canvas,
        true,
        click(edit, egui::PointerButton::Primary, false),
    );
    assert_eq!(action.edit_package_pin, Some((uid, "pin-1".into())));
}

#[test]
fn package_pin_generation_menu_targets_package_and_is_disabled_when_running() {
    let mut canvas = Canvas::empty();
    let uid = canvas.scene_mut().add_subpackage(0.0, 0.0);
    let ctx = egui::Context::default();
    let mut clipboard = None;
    let mut frame = |canvas: &mut Canvas, enabled, events| {
        let mut action = EditorCommandResult::default();
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 700.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let size = ui.available_size();
                    canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                    let (_, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                    action = editor_menu::handle(
                        canvas,
                        ui,
                        &response,
                        enabled,
                        true,
                        &mut clipboard,
                        None,
                    );
                });
            },
        );
        (output, action)
    };
    frame(&mut canvas, false, vec![]);
    let center = canvas.scene().item_by_id(&uid).unwrap().hit_rect().center();
    let point = canvas.viewport().map_from_circuit(center);
    let pos = egui::pos2(8.0 + point.x as f32, 8.0 + point.y as f32);
    let click = |pos, button, pressed| {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    };
    frame(
        &mut canvas,
        false,
        click(pos, egui::PointerButton::Secondary, true),
    );
    frame(
        &mut canvas,
        false,
        click(pos, egui::PointerButton::Secondary, false),
    );
    let (output, _) = frame(&mut canvas, false, vec![]);
    let generate = text_position(&output, "Generate Pins...");
    frame(
        &mut canvas,
        false,
        click(generate, egui::PointerButton::Primary, true),
    );
    let (_, action) = frame(
        &mut canvas,
        false,
        click(generate, egui::PointerButton::Primary, false),
    );
    assert!(action.generate_pins.is_none());
    let (output, _) = frame(&mut canvas, false, vec![]);
    let expose = text_position(&output, "Select Exposed Components");
    frame(
        &mut canvas,
        false,
        click(expose, egui::PointerButton::Primary, true),
    );
    let (_, action) = frame(
        &mut canvas,
        false,
        click(expose, egui::PointerButton::Primary, false),
    );
    assert!(action.select_exposed.is_none());
    let (output, _) = frame(&mut canvas, false, vec![]);
    let board = text_position(&output, "Edit Board Layout");
    frame(
        &mut canvas,
        false,
        click(board, egui::PointerButton::Primary, true),
    );
    let (_, action) = frame(
        &mut canvas,
        false,
        click(board, egui::PointerButton::Primary, false),
    );
    assert!(action.board_layout.is_none());
    let (output, _) = frame(&mut canvas, false, vec![]);
    let load = text_position(&output, "Load Package...");
    let save = text_position(&output, "Save Package...");
    let footprints = text_position(&output, "Footprints");
    frame(
        &mut canvas,
        false,
        click(footprints, egui::PointerButton::Primary, true),
    );
    let (output, action) = frame(
        &mut canvas,
        false,
        click(footprints, egui::PointerButton::Primary, false),
    );
    assert!(action.footprint.is_none());
    assert!(!painted_text(&output).iter().any(|text| text == "DIP-8"));
    frame(
        &mut canvas,
        false,
        click(load, egui::PointerButton::Primary, true),
    );
    let (_, action) = frame(
        &mut canvas,
        false,
        click(load, egui::PointerButton::Primary, false),
    );
    assert!(action.package_file.is_none());
    frame(
        &mut canvas,
        false,
        click(save, egui::PointerButton::Primary, true),
    );
    let (_, action) = frame(
        &mut canvas,
        false,
        click(save, egui::PointerButton::Primary, false),
    );
    assert!(
        matches!(action.package_file, Some((target, PackageFileAction::Save)) if target == uid)
    );
    frame(
        &mut canvas,
        true,
        click(pos, egui::PointerButton::Secondary, true),
    );
    frame(
        &mut canvas,
        true,
        click(pos, egui::PointerButton::Secondary, false),
    );
    let (output, _) = frame(&mut canvas, true, vec![]);
    let load = text_position(&output, "Load Package...");
    frame(
        &mut canvas,
        true,
        click(load, egui::PointerButton::Primary, true),
    );
    let (_, action) = frame(
        &mut canvas,
        true,
        click(load, egui::PointerButton::Primary, false),
    );
    assert!(
        matches!(action.package_file, Some((target, PackageFileAction::Load)) if target == uid)
    );
    frame(
        &mut canvas,
        true,
        click(pos, egui::PointerButton::Secondary, true),
    );
    frame(
        &mut canvas,
        true,
        click(pos, egui::PointerButton::Secondary, false),
    );
    let (output, _) = frame(&mut canvas, true, vec![]);
    let footprints = text_position(&output, "Footprints");
    frame(
        &mut canvas,
        true,
        click(footprints, egui::PointerButton::Primary, true),
    );
    frame(
        &mut canvas,
        true,
        click(footprints, egui::PointerButton::Primary, false),
    );
    let (output, _) = frame(&mut canvas, true, vec![]);
    let dip = text_position(&output, "DIP-24");
    frame(
        &mut canvas,
        true,
        click(dip, egui::PointerButton::Primary, true),
    );
    let (_, action) = frame(
        &mut canvas,
        true,
        click(dip, egui::PointerButton::Primary, false),
    );
    assert!(matches!(action.footprint, Some((target, Footprint::Dip24)) if target == uid));
    frame(
        &mut canvas,
        true,
        click(pos, egui::PointerButton::Secondary, true),
    );
    frame(
        &mut canvas,
        true,
        click(pos, egui::PointerButton::Secondary, false),
    );
    let (output, _) = frame(&mut canvas, true, vec![]);
    let generate = text_position(&output, "Generate Pins...");
    frame(
        &mut canvas,
        true,
        click(generate, egui::PointerButton::Primary, true),
    );
    let (_, action) = frame(
        &mut canvas,
        true,
        click(generate, egui::PointerButton::Primary, false),
    );
    assert_eq!(action.generate_pins.as_deref(), Some(uid.as_str()));
    frame(
        &mut canvas,
        true,
        click(pos, egui::PointerButton::Secondary, true),
    );
    frame(
        &mut canvas,
        true,
        click(pos, egui::PointerButton::Secondary, false),
    );
    let (output, _) = frame(&mut canvas, true, vec![]);
    let expose = text_position(&output, "Select Exposed Components");
    frame(
        &mut canvas,
        true,
        click(expose, egui::PointerButton::Primary, true),
    );
    let (_, action) = frame(
        &mut canvas,
        true,
        click(expose, egui::PointerButton::Primary, false),
    );
    assert_eq!(action.select_exposed.as_deref(), Some(uid.as_str()));
    frame(
        &mut canvas,
        true,
        click(pos, egui::PointerButton::Secondary, true),
    );
    frame(
        &mut canvas,
        true,
        click(pos, egui::PointerButton::Secondary, false),
    );
    let (output, _) = frame(&mut canvas, true, vec![]);
    let board = text_position(&output, "Edit Board Layout");
    frame(
        &mut canvas,
        true,
        click(board, egui::PointerButton::Primary, true),
    );
    let (_, action) = frame(
        &mut canvas,
        true,
        click(board, egui::PointerButton::Primary, false),
    );
    assert_eq!(action.board_layout.as_deref(), Some(uid.as_str()));
}

#[test]
fn wave_generator_context_menu_only_loads_audio_when_stopped() {
    let mut canvas = Canvas::empty();
    let uid = canvas.scene_mut().add_wave_gen(0.0, 0.0);
    let ctx = egui::Context::default();
    let mut clipboard = None;
    let mut frame = |canvas: &mut Canvas, enabled, events| {
        let mut action = EditorCommandResult::default();
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 700.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let size = ui.available_size();
                    canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                    let (_, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                    action = editor_menu::handle(
                        canvas,
                        ui,
                        &response,
                        enabled,
                        true,
                        &mut clipboard,
                        None,
                    );
                });
            },
        );
        (output, action)
    };
    frame(&mut canvas, false, vec![]);
    let center = canvas.scene().item_by_id(&uid).unwrap().hit_rect().center();
    let point = canvas.viewport().map_from_circuit(center);
    let pos = egui::pos2(8.0 + point.x as f32, 8.0 + point.y as f32);
    let click = |pos, button, pressed| {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    };
    frame(
        &mut canvas,
        false,
        click(pos, egui::PointerButton::Secondary, true),
    );
    frame(
        &mut canvas,
        false,
        click(pos, egui::PointerButton::Secondary, false),
    );
    let (output, _) = frame(&mut canvas, false, vec![]);
    let load = text_position(&output, "Load Audio File...");
    frame(
        &mut canvas,
        false,
        click(load, egui::PointerButton::Primary, true),
    );
    let (_, action) = frame(
        &mut canvas,
        false,
        click(load, egui::PointerButton::Primary, false),
    );
    assert!(action.media.is_none());
    let (output, _) = frame(&mut canvas, true, vec![]);
    let load = text_position(&output, "Load Audio File...");
    frame(
        &mut canvas,
        true,
        click(load, egui::PointerButton::Primary, true),
    );
    let (_, action) = frame(
        &mut canvas,
        true,
        click(load, egui::PointerButton::Primary, false),
    );
    assert!(matches!(action.media, Some((target, MediaAction::LoadAudio)) if target == uid));
}

#[test]
fn sd_card_context_menu_disables_changes_during_simulation() {
    let mut canvas = Canvas::empty();
    let uid = canvas.scene_mut().add_sdcard(0.0, 0.0);
    let ctx = egui::Context::default();
    let mut clipboard = None;
    let mut frame = |canvas: &mut Canvas, enabled, events| {
        let mut action = EditorCommandResult::default();
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 700.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let size = ui.available_size();
                    canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                    let (_, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                    action = editor_menu::handle(
                        canvas,
                        ui,
                        &response,
                        enabled,
                        true,
                        &mut clipboard,
                        None,
                    );
                });
            },
        );
        (output, action)
    };
    frame(&mut canvas, false, vec![]);
    let center = canvas.scene().item_by_id(&uid).unwrap().hit_rect().center();
    let point = canvas.viewport().map_from_circuit(center);
    let pos = egui::pos2(8.0 + point.x as f32, 8.0 + point.y as f32);
    let click = |pos, button, pressed| {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    };
    frame(
        &mut canvas,
        false,
        click(pos, egui::PointerButton::Secondary, true),
    );
    frame(
        &mut canvas,
        false,
        click(pos, egui::PointerButton::Secondary, false),
    );
    let (output, _) = frame(&mut canvas, false, vec![]);
    let load = text_position(&output, "Load .img File...");
    text_position(&output, "Eject SD card");
    frame(
        &mut canvas,
        false,
        click(load, egui::PointerButton::Primary, true),
    );
    let (_, action) = frame(
        &mut canvas,
        false,
        click(load, egui::PointerButton::Primary, false),
    );
    assert!(action.sd_card.is_none());
    let (output, _) = frame(&mut canvas, true, vec![]);
    let load = text_position(&output, "Load .img File...");
    frame(
        &mut canvas,
        true,
        click(load, egui::PointerButton::Primary, true),
    );
    let (_, action) = frame(
        &mut canvas,
        true,
        click(load, egui::PointerButton::Primary, false),
    );
    assert!(matches!(action.sd_card, Some((target, SdCardAction::Load)) if target == uid));
}
