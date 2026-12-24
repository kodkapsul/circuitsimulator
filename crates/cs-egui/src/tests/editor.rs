use super::*;

#[test]
fn stopped_canvas_selects_and_deletes_components_and_wires() {
    fn frame(
        ctx: &egui::Context,
        canvas: &mut Canvas,
        enabled: bool,
        time: f64,
        events: Vec<egui::Event>,
    ) -> (egui::Rect, bool) {
        let mut rect = egui::Rect::NOTHING;
        let mut deleted = false;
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
                    deleted = canvas_input::delete_on_key(canvas, ui, &response, enabled);
                });
            },
        );
        (rect, deleted)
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
    fn delete_key() -> Vec<egui::Event> {
        [true, false]
            .into_iter()
            .map(|pressed| egui::Event::Key {
                key: egui::Key::Delete,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            })
            .collect()
    }

    let ctx = egui::Context::default();
    let mut canvas = Canvas::empty();
    canvas.scene_mut().add_default_resistor(0.0, 0.0);
    canvas.scene_mut().add_default_resistor(80.0, 0.0);
    canvas.scene_mut().connect_pins(
        "Resistor-1-rPin",
        Point::new(16.0, 0.0),
        "Resistor-2-lPin",
        Point::new(64.0, 0.0),
    );
    canvas.mark_saved();
    let original = canvas.to_circ1();
    let (rect, _) = frame(&ctx, &mut canvas, true, 0.0, vec![]);
    let to_screen = |canvas: &Canvas, point: Point| {
        let mapped = canvas.viewport().map_from_circuit(point);
        rect.min + egui::vec2(mapped.x as f32, mapped.y as f32)
    };
    let component = to_screen(&canvas, Point::new(0.0, 0.0));
    frame(&ctx, &mut canvas, false, 0.1, click(component, true));
    frame(&ctx, &mut canvas, false, 0.2, click(component, false));
    assert!(!canvas.scene().any_selected());

    frame(&ctx, &mut canvas, true, 1.0, click(component, true));
    frame(&ctx, &mut canvas, true, 1.1, click(component, false));
    assert!(canvas.scene().item_by_id("Resistor-1").unwrap().selected);
    assert!(!canvas.is_modified());
    let (_, deleted) = frame(&ctx, &mut canvas, false, 1.2, delete_key());
    assert!(!deleted);
    assert_eq!(canvas.to_circ1(), original);
    let (_, deleted) = frame(&ctx, &mut canvas, true, 1.3, delete_key());
    assert!(deleted);
    assert!(canvas.scene().item_by_id("Resistor-1").is_none());
    assert!(canvas.scene().wires().is_empty());
    assert!(canvas.is_modified());
    canvas.undo();
    assert_eq!(canvas.to_circ1(), original);

    let wire = to_screen(&canvas, Point::new(40.0, 0.0));
    frame(&ctx, &mut canvas, true, 2.0, click(wire, true));
    frame(&ctx, &mut canvas, true, 2.1, click(wire, false));
    assert!(canvas.scene().wires()[0].selected);
    let (_, deleted) = frame(&ctx, &mut canvas, true, 2.2, delete_key());
    assert!(deleted);
    assert!(canvas.scene().wires().is_empty());
    assert_eq!(canvas.scene().items().len(), 2);
    canvas.undo();
    assert_eq!(canvas.to_circ1(), original);
    assert!(canvas.scene().wires()[0].selected);
    let (_, deleted) = frame(&ctx, &mut canvas, false, 2.3, delete_key());
    assert!(!deleted);
    assert_eq!(canvas.to_circ1(), original);
    let empty = to_screen(&canvas, Point::new(200.0, 100.0));
    frame(&ctx, &mut canvas, true, 3.0, click(empty, true));
    frame(&ctx, &mut canvas, true, 3.1, click(empty, false));
    assert!(!canvas.scene().any_selected());
    assert!(!canvas.is_modified());

    canvas.scene_mut().add_default_resistor(40.0, 60.0);
    assert!(
        canvas
            .scene_mut()
            .splice_and_start(0, Point::new(40.0, 0.0))
    );
    let branch_pin = canvas.scene().hit_pin(Point::new(24.0, 60.0)).unwrap();
    assert!(
        canvas
            .scene_mut()
            .close_wire(&branch_pin, Point::new(24.0, 60.0))
    );
    let original = canvas.to_circ1();
    let node = to_screen(&canvas, Point::new(40.0, 0.0));
    frame(&ctx, &mut canvas, true, 4.0, click(node, true));
    frame(&ctx, &mut canvas, true, 4.1, click(node, false));
    assert!(
        canvas
            .scene()
            .items()
            .iter()
            .any(|item| item.is_node() && item.selected)
    );
    let (_, deleted) = frame(&ctx, &mut canvas, true, 4.2, delete_key());
    assert!(deleted);
    assert!(canvas.scene().wires().is_empty());
    canvas.undo();
    assert_eq!(canvas.to_circ1(), original);
}

#[test]
fn terminal_open_button_works_after_stopped_editor_pointer_release() {
    fn frame(
        ctx: &egui::Context,
        canvas: &mut Canvas,
        pointer: &mut Option<EditorPointer>,
        events: Vec<egui::Event>,
    ) -> (egui::Rect, Option<MonitorPort>) {
        let mut rect = egui::Rect::NOTHING;
        let mut result = None;
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640.0, 400.0),
                )),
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
                    canvas_input::editor_pointer_input(canvas, ui, &response, pointer, true);
                    result =
                        canvas_input::serial_monitor_on_click(canvas, &response, pointer.is_none());
                });
            },
        );
        (rect, result)
    }
    let ctx = egui::Context::default();
    let mut canvas = Canvas::empty();
    let uid = canvas.scene_mut().add_serial_term(0.0, 0.0);
    let expected = peripheral_monitor::ports_for(&canvas, &uid).remove(0);
    let mut pointer = None;
    let (rect, _) = frame(&ctx, &mut canvas, &mut pointer, vec![]);
    let point = canvas.viewport().map_from_circuit(Point::new(30.0, 0.0));
    let pos = rect.min + egui::vec2(point.x as f32, point.y as f32);
    let mut result = None;
    for pressed in [true, false] {
        result = frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        )
        .1;
    }
    assert_eq!(result, Some(expected));
}

#[test]
fn stopped_canvas_draws_and_cancels_wires() {
    fn frame(
        ctx: &egui::Context,
        canvas: &mut Canvas,
        pointer: &mut Option<EditorPointer>,
        enabled: bool,
        time: f64,
        events: Vec<egui::Event>,
    ) -> egui::Rect {
        frame_with_modifiers(
            ctx,
            canvas,
            pointer,
            enabled,
            time,
            events,
            egui::Modifiers::NONE,
        )
    }
    fn frame_with_modifiers(
        ctx: &egui::Context,
        canvas: &mut Canvas,
        pointer: &mut Option<EditorPointer>,
        enabled: bool,
        time: f64,
        events: Vec<egui::Event>,
        modifiers: egui::Modifiers,
    ) -> egui::Rect {
        let mut rect = egui::Rect::NOTHING;
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640.0, 400.0),
                )),
                time: Some(time),
                events,
                modifiers,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let size = ui.available_size();
                    canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                    let (area, response) =
                        ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                    rect = area;
                    let (_, consumed) =
                        canvas_input::editor_pointer_input(canvas, ui, &response, pointer, enabled);
                    let normal = enabled && !consumed && !canvas.scene().drawing();
                    canvas_input::select_on_click(canvas, &response, normal);
                });
            },
        );
        rect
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
    let mut canvas = Canvas::empty();
    canvas.scene_mut().add_default_resistor(0.0, 0.0);
    canvas.scene_mut().add_default_resistor(80.0, 0.0);
    canvas.scene_mut().add_default_resistor(40.0, 80.0);
    canvas.scene_mut().add_default_resistor(240.0, 80.0);
    canvas.scene_mut().add_node(150.0, 80.0);
    canvas.mark_saved();
    let original = canvas.to_circ1();
    let mut pointer = None;
    let rect = frame(&ctx, &mut canvas, &mut pointer, true, 0.0, vec![]);
    let to_screen = |canvas: &Canvas, point: Point| {
        let item = canvas.viewport().map_from_circuit(point);
        rect.min + egui::vec2(item.x as f32, item.y as f32)
    };
    let start = to_screen(&canvas, Point::new(16.0, 0.0));
    let end = to_screen(&canvas, Point::new(64.0, 0.0));
    let corner = to_screen(&canvas, Point::new(40.0, 24.0));
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        false,
        0.1,
        click(start, true),
    );
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        false,
        0.2,
        click(start, false),
    );
    assert!(!canvas.scene().drawing());
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        0.3,
        click(start, true),
    );
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        0.4,
        click(start, false),
    );
    assert!(canvas.scene().drawing());
    assert!(!canvas.can_undo());
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        0.41,
        vec![egui::Event::PointerMoved(corner)],
    );
    let orthogonal = canvas.scene().wires()[0].points.clone();
    frame_with_modifiers(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        0.42,
        vec![],
        egui::Modifiers {
            shift: true,
            ..egui::Modifiers::NONE
        },
    );
    assert!(
        canvas.scene().wires()[0]
            .points
            .windows(2)
            .any(|p| p[0].x != p[1].x && p[0].y != p[1].y)
    );
    frame(&ctx, &mut canvas, &mut pointer, true, 0.43, vec![]);
    assert_eq!(canvas.scene().wires()[0].points, orthogonal);
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        0.5,
        click(corner, true),
    );
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        0.6,
        click(corner, false),
    );
    frame(&ctx, &mut canvas, &mut pointer, true, 0.7, click(end, true));
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        0.8,
        click(end, false),
    );
    assert!(!canvas.scene().drawing());
    let wire = &canvas.scene().wires()[0];
    assert_eq!(wire.start_pin, "Resistor-1-rPin");
    assert_eq!(wire.end_pin.as_deref(), Some("Resistor-2-lPin"));
    assert!(wire.points.iter().any(|point| point.y == 24.0));
    let connected = canvas.to_circ1();
    canvas.undo();
    assert_eq!(canvas.to_circ1(), original);
    canvas.redo();
    assert_eq!(canvas.to_circ1(), connected);

    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        1.0,
        click(start, true),
    );
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        1.1,
        click(start, false),
    );
    assert!(canvas.scene().drawing());
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        1.15,
        vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    assert!(!canvas.scene().drawing());
    assert_eq!(canvas.to_circ1(), connected);
    let branch = to_screen(&canvas, Point::new(24.0, 80.0));
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        1.2,
        click(branch, true),
    );
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        1.3,
        click(branch, false),
    );
    assert!(canvas.scene().drawing());
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        1.4,
        vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    assert!(!canvas.scene().drawing());
    assert_eq!(canvas.to_circ1(), connected);

    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        1.5,
        click(branch, true),
    );
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        1.6,
        click(branch, false),
    );
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        1.7,
        vec![egui::Event::WindowFocused(false)],
    );
    assert!(!canvas.scene().drawing());
    assert_eq!(canvas.to_circ1(), connected);

    let segment = canvas.scene().wires()[0]
        .points
        .windows(2)
        .max_by(|a, b| a[0].distance(a[1]).total_cmp(&b[0].distance(b[1])))
        .unwrap();
    let midpoint = Point::new(
        (segment[0].x + segment[1].x) / 2.0,
        (segment[0].y + segment[1].y) / 2.0,
    );
    assert!(matches!(
        canvas.scene().hit_top(midpoint),
        Some(HitTarget::Wire { .. })
    ));
    let wire = to_screen(&canvas, midpoint);
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        2.0,
        click(branch, true),
    );
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        2.1,
        click(branch, false),
    );
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        2.2,
        click(wire, true),
    );
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        2.3,
        click(wire, false),
    );
    assert!(!canvas.scene().drawing());
    assert_eq!(canvas.scene().wires().len(), 3);
    assert_eq!(
        canvas
            .scene()
            .items()
            .iter()
            .filter(|item| item.is_node())
            .count(),
        2
    );
    let branched = canvas.to_circ1();
    let mut reloaded = Canvas::empty();
    reloaded.load_circ1(&branched, None).unwrap();
    assert_eq!(reloaded.to_circ1(), branched);
    canvas.undo();
    assert_eq!(canvas.to_circ1(), connected);
    canvas.redo();
    assert_eq!(canvas.to_circ1(), branched);

    let junction = to_screen(&canvas, midpoint);
    let free = to_screen(&canvas, Point::new(224.0, 80.0));
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        3.0,
        click(junction, true),
    );
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        3.1,
        click(junction, false),
    );
    assert!(canvas.scene().drawing());
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        3.2,
        click(junction, true),
    );
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        3.3,
        click(junction, false),
    );
    assert!(canvas.scene().drawing());
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        3.4,
        click(free, true),
    );
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        3.5,
        click(free, false),
    );
    assert!(!canvas.scene().drawing());
    assert!(canvas.scene().pin_connected("Resistor-4-lPin"));
    canvas.undo();
    assert_eq!(canvas.to_circ1(), branched);

    let shift = egui::Modifiers {
        shift: true,
        ..egui::Modifiers::NONE
    };
    for (time, pressed) in [(5.0, true), (5.1, false)] {
        frame_with_modifiers(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            time,
            vec![
                egui::Event::PointerMoved(junction),
                egui::Event::PointerButton {
                    pos: junction,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: shift,
                },
            ],
            shift,
        );
    }
    assert!(!canvas.scene().drawing());
    assert!(
        canvas
            .scene()
            .items()
            .iter()
            .any(|item| item.is_node() && item.selected)
    );
    assert!(canvas.delete_selected().history);
    canvas.undo();
    assert_eq!(canvas.to_circ1(), branched);
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        4.0,
        click(free, true),
    );
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        4.1,
        click(free, false),
    );
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        4.2,
        click(junction, true),
    );
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        4.3,
        click(junction, false),
    );
    assert!(!canvas.scene().drawing());
    assert!(canvas.scene().pin_connected("Resistor-4-lPin"));
    canvas.undo();
    assert_eq!(canvas.to_circ1(), branched);
}

#[test]
fn region_selection_moves_and_deletes_a_group_without_editing_during_selection() {
    fn frame(
        ctx: &egui::Context,
        canvas: &mut Canvas,
        pointer: &mut Option<EditorPointer>,
        enabled: bool,
        events: Vec<egui::Event>,
    ) -> egui::Rect {
        let mut rect = egui::Rect::NOTHING;
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640.0, 400.0),
                )),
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
                    let (changed, consumed) =
                        canvas_input::editor_pointer_input(canvas, ui, &response, pointer, enabled);
                    assert!(!changed || !canvas.banding());
                    let normal = enabled && !consumed && !canvas.scene().drawing();
                    canvas_input::select_on_click(canvas, &response, normal);
                    canvas_input::delete_on_key(canvas, ui, &response, normal && pointer.is_none());
                });
            },
        );
        rect
    }
    fn button(pos: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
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
    let mut canvas = Canvas::empty();
    canvas.scene_mut().add_default_resistor(0.0, 0.0);
    canvas.scene_mut().add_default_resistor(80.0, 0.0);
    canvas.scene_mut().add_default_resistor(180.0, 80.0);
    canvas.scene_mut().connect_pins(
        "Resistor-1-rPin",
        Point::new(16.0, 0.0),
        "Resistor-2-lPin",
        Point::new(64.0, 0.0),
    );
    canvas.mark_saved();
    let original = canvas.to_circ1();
    let mut pointer = None;
    let rect = frame(&ctx, &mut canvas, &mut pointer, true, vec![]);
    let viewport = canvas.viewport().clone();
    let screen = |point: Point| {
        let item = viewport.map_from_circuit(point);
        rect.min + egui::vec2(item.x as f32, item.y as f32)
    };
    let start = screen(Point::new(110.0, 30.0));
    let end = screen(Point::new(-30.0, -30.0));
    frame(&ctx, &mut canvas, &mut pointer, false, button(start, true));
    frame(&ctx, &mut canvas, &mut pointer, false, button(end, false));
    assert!(!canvas.scene().any_selected());
    frame(&ctx, &mut canvas, &mut pointer, true, button(start, true));
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        vec![egui::Event::PointerMoved(end)],
    );
    assert!(canvas.banding());
    assert!(canvas.band_item_rect().w > 0.0);
    assert_eq!(canvas.scene().selected_count(), 3);
    assert!(!canvas.can_undo());
    frame(&ctx, &mut canvas, &mut pointer, true, button(end, false));
    assert!(!canvas.banding());
    assert_eq!(canvas.scene().selected_count(), 3);
    assert!(!canvas.is_modified());
    for point in [Point::zero(), Point::new(40.0, 0.0)] {
        let from = screen(point);
        let to = from + egui::vec2(24.0, 16.0);
        frame(&ctx, &mut canvas, &mut pointer, true, button(from, true));
        frame(
            &ctx,
            &mut canvas,
            &mut pointer,
            true,
            vec![egui::Event::PointerMoved(to)],
        );
        frame(&ctx, &mut canvas, &mut pointer, true, button(to, false));
        assert_eq!(canvas.scene().item_by_id("Resistor-1").unwrap().x, 24.0);
        assert_eq!(canvas.scene().item_by_id("Resistor-2").unwrap().x, 104.0);
        assert_eq!(canvas.scene().item_by_id("Resistor-3").unwrap().x, 180.0);
        let wire = &canvas.scene().wires()[0];
        assert_eq!(
            wire.points[0],
            canvas.scene().pin_scene(&wire.start_pin).unwrap()
        );
        assert_eq!(
            *wire.points.last().unwrap(),
            canvas
                .scene()
                .pin_scene(wire.end_pin.as_ref().unwrap())
                .unwrap()
        );
        canvas.undo();
        assert_eq!(canvas.to_circ1(), original);
        canvas.redo();
        assert_eq!(canvas.scene().item_by_id("Resistor-1").unwrap().x, 24.0);
        canvas.undo();
    }
    let deletion = || {
        vec![egui::Event::Key {
            key: egui::Key::Delete,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]
    };
    frame(&ctx, &mut canvas, &mut pointer, false, deletion());
    assert_eq!(canvas.scene().items().len(), 3);
    frame(&ctx, &mut canvas, &mut pointer, true, deletion());
    assert_eq!(canvas.scene().items().len(), 1);
    assert!(canvas.scene().item_by_id("Resistor-3").is_some());
    assert!(canvas.scene().wires().is_empty());
    canvas.undo();
    assert_eq!(canvas.to_circ1(), original);
    frame(&ctx, &mut canvas, &mut pointer, true, button(start, true));
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        vec![egui::Event::PointerMoved(end)],
    );
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        vec![egui::Event::WindowFocused(false)],
    );
    assert!(pointer.is_none());
    assert!(!canvas.banding());
    assert!(!canvas.is_modified());
}

#[test]
fn label_drag_moves_only_the_selected_text_and_supports_undo() {
    fn frame(
        ctx: &egui::Context,
        canvas: &mut Canvas,
        pointer: &mut Option<EditorPointer>,
        enabled: bool,
        events: Vec<egui::Event>,
    ) -> (egui::Rect, egui::CursorIcon) {
        let mut rect = egui::Rect::NOTHING;
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640.0, 400.0),
                )),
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
                    let (_, consumed) =
                        canvas_input::editor_pointer_input(canvas, ui, &response, pointer, enabled);
                    canvas_input::select_on_click(canvas, &response, enabled && !consumed);
                });
            },
        );
        (rect, output.platform_output.cursor_icon)
    }
    fn button(pos: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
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
    for rotation in [0.0, 90.0] {
        for is_val in [false, true] {
            let ctx = egui::Context::default();
            let mut canvas = Canvas::empty();
            canvas.scene_mut().add_default_resistor(0.0, 0.0);
            canvas.scene_mut().add_default_resistor(100.0, 0.0);
            canvas.scene_mut().items_mut()[0].show_id = true;
            canvas.scene_mut().items_mut()[0].rotation = rotation;
            let start_pin = canvas.scene().pin_scene("Resistor-1-rPin").unwrap();
            let end_pin = canvas.scene().pin_scene("Resistor-2-lPin").unwrap();
            canvas.scene_mut().connect_pins(
                "Resistor-1-rPin",
                start_pin,
                "Resistor-2-lPin",
                end_pin,
            );
            canvas.set_zoom(1.5);
            canvas.mark_saved();
            let original = canvas.to_circ1();
            let wire = canvas.scene().wires()[0].points.clone();
            let item = &canvas.scene().items()[0];
            let label_pos = item.label_pos();
            let val_pos = item.val_pos();
            let (x, y) = if is_val { val_pos } else { label_pos };
            let scene = item.map_local(Point::new(x + 4.0, y + 4.0));
            assert!(matches!(
                canvas.scene().hit_top(scene),
                Some(HitTarget::Label { index: 0, is_val: value }) if value == is_val
            ));
            let mut pointer = None;
            let (rect, _) = frame(&ctx, &mut canvas, &mut pointer, true, vec![]);
            let pos = canvas.viewport().map_from_circuit(scene);
            let from = rect.min + egui::vec2(pos.x as f32, pos.y as f32);
            let to = from + egui::vec2(48.0, 36.0);

            let (_, cursor) = frame(
                &ctx,
                &mut canvas,
                &mut pointer,
                true,
                vec![egui::Event::PointerMoved(from)],
            );
            assert_eq!(cursor, egui::CursorIcon::Grab);
            frame(&ctx, &mut canvas, &mut pointer, true, button(from, true));
            frame(&ctx, &mut canvas, &mut pointer, true, button(from, false));
            assert!(canvas.scene().items()[0].selected);
            assert!(!canvas.can_undo());
            canvas.scene_mut().items_mut()[1].selected = true;

            frame(&ctx, &mut canvas, &mut pointer, false, button(from, true));
            frame(&ctx, &mut canvas, &mut pointer, false, button(to, false));
            assert_eq!(canvas.to_circ1(), original);

            frame(&ctx, &mut canvas, &mut pointer, true, button(from, true));
            let (_, cursor) = frame(
                &ctx,
                &mut canvas,
                &mut pointer,
                true,
                vec![egui::Event::PointerMoved(to)],
            );
            assert_eq!(cursor, egui::CursorIcon::Grabbing);
            frame(&ctx, &mut canvas, &mut pointer, true, button(to, false));
            let item = &canvas.scene().items()[0];
            assert_eq!(item.position(), Point::zero());
            assert_eq!(canvas.scene().items()[1].position(), Point::new(100.0, 0.0));
            assert_eq!(canvas.scene().wires()[0].points, wire);
            if is_val {
                assert!(item.custom_val_pos);
                assert_ne!(item.val_pos(), val_pos);
                assert_eq!(item.label_pos(), label_pos);
            } else {
                assert!(item.custom_label_pos);
                assert_ne!(item.label_pos(), label_pos);
                assert_eq!(item.val_pos(), val_pos);
            }
            assert!(canvas.is_modified());
            let moved = canvas.to_circ1();
            canvas.undo();
            assert_eq!(canvas.to_circ1(), original);
            canvas.redo();
            assert_eq!(canvas.to_circ1(), moved);
            let mut loaded = Canvas::empty();
            loaded.load_circ1(&moved, None).unwrap();
            let restored = &loaded.scene().items()[0];
            assert_eq!(restored.label_pos(), canvas.scene().items()[0].label_pos());
            assert_eq!(restored.val_pos(), canvas.scene().items()[0].val_pos());
        }
    }
}

#[test]
fn stopped_canvas_drag_moves_connected_parts_and_releases_controls() {
    fn frame(
        ctx: &egui::Context,
        canvas: &mut Canvas,
        pointer: &mut Option<EditorPointer>,
        enabled: bool,
        time: f64,
        events: Vec<egui::Event>,
    ) -> (egui::Rect, egui::CursorIcon) {
        let mut rect = egui::Rect::NOTHING;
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
                    canvas_input::editor_pointer_input(canvas, ui, &response, pointer, enabled);
                    canvas_input::select_on_click(canvas, &response, enabled);
                });
            },
        );
        (rect, output.platform_output.cursor_icon)
    }
    fn button(pos: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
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
    let mut canvas = Canvas::empty();
    canvas.scene_mut().add_default_resistor(0.0, 0.0);
    canvas.scene_mut().add_default_resistor(80.0, 0.0);
    canvas.scene_mut().connect_pins(
        "Resistor-1-rPin",
        Point::new(16.0, 0.0),
        "Resistor-2-lPin",
        Point::new(64.0, 0.0),
    );
    canvas.scene_mut().add_push(0.0, 80.0);
    canvas.scene_mut().add_ky023(80.0, 80.0);
    canvas.mark_saved();
    let original = canvas.to_circ1();
    let mut pointer = None;
    let (rect, _) = frame(&ctx, &mut canvas, &mut pointer, true, 0.0, vec![]);
    let to_screen = |canvas: &Canvas, point: Point| {
        let item = canvas.viewport().map_from_circuit(point);
        rect.min + egui::vec2(item.x as f32, item.y as f32)
    };
    let start = to_screen(&canvas, Point::new(0.0, 0.0));
    let end = to_screen(&canvas, Point::new(24.0, 16.0));
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        0.1,
        button(start, true),
    );
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        0.2,
        vec![egui::Event::PointerMoved(end)],
    );
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        0.3,
        button(end, false),
    );
    let resistor = canvas.scene().item_by_id("Resistor-1").unwrap();
    assert_eq!((resistor.x, resistor.y), (24.0, 16.0));
    let wire = &canvas.scene().wires()[0];
    assert_eq!(
        wire.points[0],
        canvas.scene().pin_scene("Resistor-1-rPin").unwrap()
    );
    assert_eq!(
        *wire.points.last().unwrap(),
        canvas.scene().pin_scene("Resistor-2-lPin").unwrap()
    );
    assert!(canvas.can_undo());
    canvas.undo();
    assert_eq!(canvas.to_circ1(), original);

    let wire_start = to_screen(&canvas, Point::new(40.0, 0.0));
    let wire_end = to_screen(&canvas, Point::new(40.0, 16.0));
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        0.4,
        button(wire_start, true),
    );
    let (_, cursor) = frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        0.5,
        vec![egui::Event::PointerMoved(wire_end)],
    );
    assert_eq!(cursor, egui::CursorIcon::ResizeVertical);
    let (_, cursor) = frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        0.6,
        button(wire_end, false),
    );
    assert_eq!(cursor, egui::CursorIcon::Grab);
    let wire = &canvas.scene().wires()[0];
    assert!(wire.selected);
    assert_eq!(wire.start_pin, "Resistor-1-rPin");
    assert_eq!(wire.end_pin.as_deref(), Some("Resistor-2-lPin"));
    assert_eq!(wire.points[0], Point::new(16.0, 0.0));
    assert_eq!(*wire.points.last().unwrap(), Point::new(64.0, 0.0));
    assert!(wire.points.iter().any(|point| point.y == 16.0));
    let bent = canvas.to_circ1();
    let vertical_start = to_screen(&canvas, Point::new(16.0, 8.0));
    let vertical_end = to_screen(&canvas, Point::new(24.0, 8.0));
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        0.61,
        button(vertical_start, true),
    );
    let (_, cursor) = frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        0.62,
        vec![egui::Event::PointerMoved(vertical_end)],
    );
    assert_eq!(cursor, egui::CursorIcon::ResizeHorizontal);
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        0.63,
        button(vertical_end, false),
    );
    canvas.undo();
    assert_eq!(canvas.to_circ1(), bent);
    let corner = to_screen(&canvas, Point::new(16.0, 16.0));
    let corner_end = to_screen(&canvas, Point::new(24.0, 24.0));
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        0.7,
        button(corner, true),
    );
    let (_, cursor) = frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        0.8,
        vec![egui::Event::PointerMoved(corner_end)],
    );
    assert_eq!(cursor, egui::CursorIcon::Move);
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        0.9,
        button(corner_end, false),
    );
    let moved_corner = canvas.to_circ1();
    assert_ne!(moved_corner, bent);
    let wire = &canvas.scene().wires()[0];
    assert_eq!(wire.start_pin, "Resistor-1-rPin");
    assert_eq!(wire.end_pin.as_deref(), Some("Resistor-2-lPin"));
    assert_eq!(wire.points[0], Point::new(16.0, 0.0));
    assert_eq!(*wire.points.last().unwrap(), Point::new(64.0, 0.0));
    assert!(
        wire.points
            .windows(2)
            .all(|p| p[0].x == p[1].x || p[0].y == p[1].y)
    );
    canvas.undo();
    assert_eq!(canvas.to_circ1(), bent);
    canvas.redo();
    assert_eq!(canvas.to_circ1(), moved_corner);
    canvas.undo();
    canvas.undo();
    assert_eq!(canvas.to_circ1(), original);

    let push = to_screen(&canvas, Point::new(0.0, 80.0));
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        1.0,
        button(push, true),
    );
    let Part::Push(push_part) = &canvas.scene().item_by_id("Push-1").unwrap().kind else {
        panic!("expected pushbutton");
    };
    assert!(push_part.pressed);
    let end = to_screen(&canvas, Point::new(24.0, 80.0));
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        1.1,
        vec![egui::Event::PointerMoved(end)],
    );
    let push_part = canvas.scene().item_by_id("Push-1").unwrap();
    assert_eq!(push_part.x, 24.0);
    let Part::Push(push_part) = &push_part.kind else {
        panic!("expected pushbutton");
    };
    assert!(!push_part.pressed);
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        1.2,
        button(end, false),
    );
    canvas.undo();
    assert_eq!(canvas.to_circ1(), original);

    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        1.4,
        button(push, true),
    );
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        1.5,
        button(push, false),
    );
    let Part::Push(push_part) = &canvas.scene().item_by_id("Push-1").unwrap().kind else {
        panic!("expected pushbutton");
    };
    assert!(!push_part.pressed);
    assert_eq!(canvas.to_circ1(), original);

    let joystick = to_screen(&canvas, Point::new(80.0, 80.0));
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        2.0,
        button(joystick, true),
    );
    assert!(matches!(
        pointer.as_ref().unwrap().target,
        EditorTarget::Component { interacting: true }
    ));
    let end = to_screen(&canvas, Point::new(104.0, 80.0));
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        2.1,
        vec![egui::Event::PointerMoved(end)],
    );
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        2.2,
        vec![egui::Event::WindowFocused(false)],
    );
    assert!(pointer.is_none());
    let joystick_part = canvas.scene().item_by_id("KY023-1").unwrap();
    assert_eq!(joystick_part.x, 104.0);
    let Part::KY023(joystick_part) = &joystick_part.kind else {
        panic!("expected joystick");
    };
    assert_eq!((joystick_part.stick_x, joystick_part.stick_y), (0.0, 0.0));
    assert!(!joystick_part.btn_down);
    canvas.undo();
    assert_eq!(canvas.to_circ1(), original);

    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        false,
        3.0,
        button(start, true),
    );
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        false,
        3.1,
        vec![egui::Event::PointerMoved(end)],
    );
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        false,
        3.2,
        button(end, false),
    );
    assert_eq!(canvas.to_circ1(), original);
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        false,
        4.0,
        button(wire_start, true),
    );
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        false,
        4.1,
        vec![egui::Event::PointerMoved(wire_end)],
    );
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        false,
        4.2,
        button(wire_end, false),
    );
    assert_eq!(canvas.to_circ1(), original);
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        5.0,
        button(wire_start, true),
    );
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        5.1,
        vec![egui::Event::PointerMoved(wire_end)],
    );
    frame(
        &ctx,
        &mut canvas,
        &mut pointer,
        true,
        5.2,
        vec![egui::Event::WindowFocused(false)],
    );
    assert!(pointer.is_none());
    assert_ne!(canvas.to_circ1(), original);
    canvas.undo();
    assert_eq!(canvas.to_circ1(), original);
}

#[test]
fn exposed_selection_clicks_toggle_components_without_editing_canvas() {
    let mut canvas = Canvas::empty();
    let package = canvas.scene_mut().add_subpackage(-120.0, 0.0);
    let other_package = canvas.scene_mut().add_subpackage(-120.0, 120.0);
    let resistor = canvas.scene_mut().add_default_resistor(40.0, 0.0);
    let ctx = egui::Context::default();
    let mut pointer = None;
    let mut frame = |canvas: &mut Canvas, events| {
        let mut outcome = (false, false);
        let _ = ctx.run(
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
                    outcome = canvas_input::editor_pointer_input(
                        canvas,
                        ui,
                        &response,
                        &mut pointer,
                        true,
                    );
                    canvas_input::select_on_click(
                        canvas,
                        &response,
                        !outcome.1 && !canvas.is_linking_exposed(),
                    );
                });
            },
        );
        outcome
    };
    frame(&mut canvas, vec![]);
    canvas.start_linking(&package);
    let other_center = canvas
        .scene()
        .item_by_id(&other_package)
        .unwrap()
        .hit_rect()
        .center();
    let other_point = canvas.viewport().map_from_circuit(other_center);
    let other_pos = egui::pos2(8.0 + other_point.x as f32, 8.0 + other_point.y as f32);
    let point = canvas.viewport().map_from_circuit(Point::new(40.0, 0.0));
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
        click(other_pos, egui::PointerButton::Primary, true),
    );
    frame(
        &mut canvas,
        click(other_pos, egui::PointerButton::Primary, false),
    );
    assert!(canvas.is_linking_exposed());
    assert!(!canvas.scene().item_by_id(&other_package).unwrap().main_comp);
    let press = frame(&mut canvas, click(pos, egui::PointerButton::Primary, true));
    let release = frame(&mut canvas, click(pos, egui::PointerButton::Primary, false));
    assert_eq!(press, (true, true));
    assert!(release.1);
    assert!(canvas.scene().item_by_id(&resistor).unwrap().main_comp);
    assert!(!canvas.scene().drawing());
    assert_eq!(
        subcircuit::exposed_items(&canvas.to_circ1())[0].circ_id,
        resistor
    );
    canvas.undo();
    assert!(!canvas.scene().item_by_id(&resistor).unwrap().main_comp);
    canvas.redo();
    assert!(canvas.scene().item_by_id(&resistor).unwrap().main_comp);
    let pin = canvas
        .scene()
        .pin_scene(&format!("{resistor}-lPin"))
        .unwrap();
    let point = canvas.viewport().map_from_circuit(pin);
    let pin_pos = egui::pos2(8.0 + point.x as f32, 8.0 + point.y as f32);
    frame(
        &mut canvas,
        click(pin_pos, egui::PointerButton::Primary, true),
    );
    frame(
        &mut canvas,
        click(pin_pos, egui::PointerButton::Primary, false),
    );
    assert!(!canvas.scene().item_by_id(&resistor).unwrap().main_comp);
    assert!(!canvas.scene().drawing());
    frame(
        &mut canvas,
        click(pos, egui::PointerButton::Secondary, true),
    );
    assert!(!canvas.is_linking_exposed());
    assert!(
        frame(
            &mut canvas,
            click(pos, egui::PointerButton::Secondary, false)
        )
        .1
    );
    canvas.start_linking(&package);
    let empty = egui::pos2(30.0, 30.0);
    frame(
        &mut canvas,
        click(empty, egui::PointerButton::Primary, true),
    );
    frame(
        &mut canvas,
        click(empty, egui::PointerButton::Primary, false),
    );
    assert!(!canvas.is_linking_exposed());
    canvas.start_linking(&package);
    frame(&mut canvas, click(pos, egui::PointerButton::Primary, true));
    frame(&mut canvas, click(pos, egui::PointerButton::Primary, false));
    assert!(canvas.is_linking_exposed());
    frame(
        &mut canvas,
        vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    assert!(!canvas.is_linking_exposed());
}

#[test]
fn board_layout_pointer_moves_rotates_and_finishes_on_focus_loss() {
    let mut canvas = Canvas::empty();
    let package = canvas.scene_mut().add_subpackage(-120.0, -80.0);
    let led = canvas.scene_mut().add_led(216.0, 40.0);
    let schematic_position = canvas.scene().item_by_id(&led).unwrap().position();
    let ctx = egui::Context::default();
    let mut pointer = None;
    let mut frame = |canvas: &mut Canvas, events| {
        let mut outcome = (false, false);
        let _ = ctx.run(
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
                    outcome = canvas_input::editor_pointer_input(
                        canvas,
                        ui,
                        &response,
                        &mut pointer,
                        true,
                    );
                    canvas_input::select_on_click(
                        canvas,
                        &response,
                        !outcome.1 && !canvas.is_board_layout(),
                    );
                });
            },
        );
        outcome
    };
    frame(&mut canvas, vec![]);
    canvas.enter_board_layout(&package);
    let screen = |canvas: &Canvas, point| {
        let point = canvas.viewport().map_from_circuit(point);
        egui::pos2(8.0 + point.x as f32, 8.0 + point.y as f32)
    };
    let start = screen(&canvas, canvas.scene().item_by_id(&led).unwrap().position());
    let end = screen(&canvas, Point::new(16.0, 16.0));
    frame(
        &mut canvas,
        vec![
            egui::Event::PointerMoved(start),
            egui::Event::PointerButton {
                pos: start,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    frame(&mut canvas, vec![egui::Event::PointerMoved(end)]);
    assert!(frame(&mut canvas, vec![egui::Event::WindowFocused(false)]).0);
    assert!(canvas.to_circ1().contains("boardPos="));
    frame(
        &mut canvas,
        vec![egui::Event::Key {
            key: egui::Key::R,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    let rotation = canvas.scene().item_by_id(&led).unwrap().rotation;
    assert_ne!(rotation, 0.0);
    canvas.undo();
    assert_ne!(canvas.scene().item_by_id(&led).unwrap().rotation, rotation);
    canvas.redo();
    assert_eq!(canvas.scene().item_by_id(&led).unwrap().rotation, rotation);
    frame(
        &mut canvas,
        vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    assert!(!canvas.is_board_layout());
    assert_eq!(
        canvas.scene().item_by_id(&led).unwrap().position(),
        schematic_position
    );
    assert!(canvas.scene().item_by_id(&led).unwrap().board.is_some());
    assert!(!canvas.scene().drawing());
}
