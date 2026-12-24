use super::*;

#[test]
fn input_pans_and_zooms_without_editing_the_circuit() {
    let mut canvas = Canvas::new();
    let circuit_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("cs-engine")
        .join("tests")
        .join("fixtures")
        .join("divider.sim1");
    let circuit = fs::read_to_string(&circuit_path).expect("read circuit fixture");
    canvas
        .load_circ1(&circuit, Some(circuit_path.to_string_lossy().into_owned()))
        .expect("load circuit fixture");
    let original = canvas.to_circ1();
    let ctx = egui::Context::default();
    input_frame(&ctx, &mut canvas, vec![]);
    let pointer = egui::pos2(100.0, 80.0);
    let rect = input_frame(&ctx, &mut canvas, vec![egui::Event::PointerMoved(pointer)]);
    let anchor = Point::new(
        f64::from(pointer.x - rect.min.x),
        f64::from(pointer.y - rect.min.y),
    );
    let before = canvas.viewport().map_to_circuit(anchor);
    let initial_zoom = canvas.viewport().zoom();
    input_frame(
        &ctx,
        &mut canvas,
        vec![egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, 1.0),
            modifiers: egui::Modifiers::CTRL,
        }],
    );
    let zoom = canvas.viewport().zoom();
    assert!(
        (zoom - initial_zoom * 2f64.powf(120.0 / 700.0)).abs() < 1e-8,
        "initial zoom {initial_zoom}, resulting zoom {zoom}"
    );
    let after = canvas.viewport().map_to_circuit(anchor);
    assert!((before.x - after.x).abs() < 1e-8);
    assert!((before.y - after.y).abs() < 1e-8);

    let center = canvas.viewport().center();
    input_frame(
        &ctx,
        &mut canvas,
        vec![egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(1.0, -1.0),
            modifiers: egui::Modifiers::NONE,
        }],
    );
    let panned = canvas.viewport().center();
    assert_eq!(panned.x, center.x);
    assert!((panned.y - (center.y + 24.0 / zoom)).abs() < 1e-8);

    input_frame(
        &ctx,
        &mut canvas,
        vec![egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(4.0, 7.0),
            modifiers: egui::Modifiers::NONE,
        }],
    );
    let trackpad = canvas.viewport().center();
    assert_eq!(trackpad.x, panned.x);
    assert!((trackpad.y - (panned.y - 7.0 / zoom)).abs() < 1e-8);

    input_frame(
        &ctx,
        &mut canvas,
        vec![egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, 5.0),
            modifiers: egui::Modifiers {
                shift: true,
                ..Default::default()
            },
        }],
    );
    let shift_panned = canvas.viewport().center();
    assert!((shift_panned.y - (trackpad.y - 5.0 / zoom)).abs() < 1e-8);

    input_frame(
        &ctx,
        &mut canvas,
        vec![egui::Event::PointerButton {
            pos: pointer,
            button: egui::PointerButton::Middle,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    input_frame(
        &ctx,
        &mut canvas,
        vec![egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(1.0, -1.0),
            modifiers: egui::Modifiers::NONE,
        }],
    );
    assert_eq!(canvas.viewport().center(), shift_panned);
    input_frame(
        &ctx,
        &mut canvas,
        vec![egui::Event::PointerMoved(pointer + egui::vec2(20.0, 10.0))],
    );
    let dragged = canvas.viewport().center();
    assert!((dragged.x - (shift_panned.x - 20.0 / zoom)).abs() < 1e-8);
    assert!((dragged.y - (shift_panned.y - 10.0 / zoom)).abs() < 1e-8);

    for _ in 0..3 {
        input_frame(
            &ctx,
            &mut canvas,
            vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: egui::vec2(1.0, -1.0),
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert_eq!(canvas.viewport().center(), dragged);
    }

    input_frame(
        &ctx,
        &mut canvas,
        vec![
            egui::Event::PointerButton {
                pos: pointer + egui::vec2(20.0, 10.0),
                button: egui::PointerButton::Middle,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerMoved(egui::pos2(1.0, 1.0)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: egui::vec2(0.0, 1.0),
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    assert_eq!(canvas.viewport().center(), dragged);
    input_frame(
        &ctx,
        &mut canvas,
        vec![
            egui::Event::PointerMoved(pointer),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: egui::vec2(-1.0, 0.0),
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    assert_eq!(canvas.viewport().center(), dragged);
    assert_eq!(canvas.to_circ1(), original);
}

#[test]
fn primary_pointer_is_captured_released_and_cancelled() {
    let ctx = egui::Context::default();
    let mut canvas = Canvas::new();
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("cs-engine")
        .join("tests")
        .join("fixtures")
        .join("divider.sim1");
    let mut worker = Worker::start(
        fs::read_to_string(&path).unwrap(),
        path.to_str().unwrap().into(),
        ctx.clone(),
        None,
    )
    .unwrap();
    let mut captured = false;
    let mut frame = |events| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(320.0, 240.0),
            )),
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let size = ui.available_size();
                canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                let (_, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                canvas_input::pointer_input(&canvas, ui, &response, &mut captured, &worker)
                    .unwrap();
            });
        });
        captured
    };
    let inside = egui::pos2(100.0, 80.0);
    frame(vec![egui::Event::PointerMoved(inside)]);
    assert!(frame(vec![egui::Event::PointerButton {
        pos: inside,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    }]));
    let outside = egui::pos2(400.0, 300.0);
    assert!(!frame(vec![
        egui::Event::PointerMoved(outside),
        egui::Event::PointerButton {
            pos: outside,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        },
    ]));
    frame(vec![egui::Event::PointerMoved(inside)]);
    assert!(frame(vec![egui::Event::PointerButton {
        pos: inside,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    }]));
    assert!(!frame(vec![egui::Event::WindowFocused(false)]));
    worker.stop().unwrap();
}

#[test]
fn primary_pointer_drag_reaches_simulated_joystick() {
    use std::sync::mpsc;

    use cs_engine::components::Part;

    let source = r#"<circuit version="1.0.0">
<item itemtype="KY023" CircId="Joy-1" Pos="0,0" />
</circuit>"#;
    let ctx = egui::Context::default();
    let mut canvas = Canvas::new();
    canvas
        .load_circ1(source, Some("joystick.sim1".into()))
        .unwrap();
    let mut worker =
        Worker::start(source.into(), "joystick.sim1".into(), ctx.clone(), None).unwrap();
    worker.pause().unwrap();
    let mut captured = false;
    let mut frame = |events| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(320.0, 240.0),
            )),
            events,
            ..Default::default()
        };
        let mut joystick = egui::Pos2::ZERO;
        let mut zoom = 0.0;
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let size = ui.available_size();
                canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                let p = canvas.viewport().map_from_circuit(Point::new(0.0, -8.0));
                joystick = rect.min + egui::vec2(p.x as f32, p.y as f32);
                zoom = canvas.viewport().zoom() as f32;
                canvas_input::pointer_input(&canvas, ui, &response, &mut captured, &worker)
                    .unwrap();
            });
        });
        (joystick, zoom)
    };
    let (start, zoom) = frame(Vec::new());
    frame(vec![egui::Event::PointerMoved(start)]);
    frame(vec![egui::Event::PointerButton {
        pos: start,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    }]);
    let end = start + egui::vec2(13.0 * zoom, 0.0);
    frame(vec![egui::Event::PointerMoved(end)]);
    let (sender, receiver) = mpsc::channel();
    worker
        .inspect(move |canvas| {
            let item = canvas.scene().item_by_id("Joy-1").unwrap();
            let Part::KY023(joy) = &item.kind else {
                panic!("expected joystick");
            };
            sender.send(joy.stick_x).unwrap();
        })
        .unwrap();
    let x = receiver.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!((x - 25.0).abs() < 0.01);
    frame(vec![egui::Event::PointerButton {
        pos: end,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    worker.stop().unwrap();
}

#[test]
fn component_keys_follow_canvas_focus_and_keyboard_text() {
    use std::sync::mpsc;

    use cs_engine::components::Part;

    let source = r#"<circuit version="1.0.0">
<item itemtype="Push" CircId="Push-1" Pos="0,0" Key="f" />
<item itemtype="Switch" CircId="Switch-1" Pos="80,0" Key="s" Checked="false" />
<item itemtype="KeyPad" CircId="Pad-1" Pos="160,0" />
</circuit>"#;
    let ctx = egui::Context::default();
    let mut canvas = Canvas::new();
    canvas.load_circ1(source, Some("keys.sim1".into())).unwrap();
    let mut worker = Worker::start(source.into(), "keys.sim1".into(), ctx.clone(), None).unwrap();
    worker.pause().unwrap();
    let inspect = |worker: &Worker| {
        let (sender, receiver) = mpsc::channel();
        worker
            .inspect(move |canvas| {
                let push = canvas.scene().item_by_id("Push-1").unwrap().pressed();
                let switch = canvas.scene().item_by_id("Switch-1").unwrap().closed();
                let pad = canvas.scene().item_by_id("Pad-1").unwrap();
                let Part::KeyPad(pad) = &pad.kind else {
                    panic!("expected keypad");
                };
                sender.send((push, switch, pad.pressed)).unwrap();
            })
            .unwrap();
        receiver.recv_timeout(Duration::from_secs(10)).unwrap()
    };
    let mut keyboard = KeyboardInput::default();
    let mut captured = false;
    let mut text = String::new();
    let mut frame = |events| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(320.0, 240.0),
            )),
            events,
            ..Default::default()
        };
        let mut field = egui::Pos2::ZERO;
        let mut canvas_pos = egui::Pos2::ZERO;
        let _ = ctx.run(input, |ctx| {
            egui::TopBottomPanel::top("test-field").show(ctx, |ui| {
                field = ui.text_edit_singleline(&mut text).rect.center();
            });
            egui::CentralPanel::default().show(ctx, |ui| {
                let size = ui.available_size();
                canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                canvas_pos = rect.center();
                canvas_input::pointer_input(&canvas, ui, &response, &mut captured, &worker)
                    .unwrap();
                canvas_input::keyboard_input(ui, &response, &mut keyboard, &worker).unwrap();
            });
        });
        (field, canvas_pos, text.clone())
    };
    let click = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let key = |key, pressed, repeat, modifiers| egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat,
        modifiers,
    };
    let (field, canvas_pos, _) = frame(Vec::new());
    frame(vec![egui::Event::PointerMoved(canvas_pos)]);
    frame(vec![click(canvas_pos, true)]);
    frame(vec![click(canvas_pos, false)]);
    let (sender, receiver) = mpsc::channel();
    worker
        .inspect(move |canvas| sender.send(canvas.to_circ1()).unwrap())
        .unwrap();
    let original = receiver.recv_timeout(Duration::from_secs(10)).unwrap();
    let ctrl = egui::Modifiers {
        ctrl: true,
        ..Default::default()
    };
    frame(vec![
        key(egui::Key::Delete, true, false, egui::Modifiers::NONE),
        key(egui::Key::Backspace, true, false, egui::Modifiers::NONE),
        key(egui::Key::X, true, false, ctrl),
        egui::Event::Text("x".into()),
    ]);
    let (sender, receiver) = mpsc::channel();
    worker
        .inspect(move |canvas| {
            sender
                .send((canvas.to_circ1(), canvas.sim_running()))
                .unwrap()
        })
        .unwrap();
    let (after, running) = receiver.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(after, original);
    assert!(running);
    frame(vec![
        key(egui::Key::F, true, false, egui::Modifiers::NONE),
        egui::Event::Text("f".into()),
    ]);
    assert!(inspect(&worker).0);

    frame(vec![egui::Event::PointerMoved(field)]);
    frame(vec![click(field, true)]);
    frame(vec![click(field, false)]);
    assert!(!inspect(&worker).0);
    let (_, _, typed) = frame(vec![
        key(egui::Key::F, true, false, egui::Modifiers::NONE),
        egui::Event::Text("f".into()),
    ]);
    assert_eq!(typed, "f");
    assert!(!inspect(&worker).0);
    frame(vec![key(egui::Key::F, false, false, egui::Modifiers::NONE)]);

    frame(vec![egui::Event::PointerMoved(canvas_pos)]);
    frame(vec![click(canvas_pos, true)]);
    frame(vec![click(canvas_pos, false)]);
    let shift = egui::Modifiers {
        shift: true,
        ..Default::default()
    };
    frame(vec![
        key(egui::Key::Num3, true, false, shift),
        egui::Event::Text("#".into()),
    ]);
    assert_eq!(inspect(&worker).2, Some((3, 2)));
    frame(vec![egui::Event::Key {
        key: egui::Key::Colon,
        physical_key: Some(egui::Key::Num3),
        pressed: false,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    assert_eq!(inspect(&worker).2, None);

    frame(vec![
        key(egui::Key::S, true, false, egui::Modifiers::NONE),
        egui::Event::Text("s".into()),
    ]);
    assert!(inspect(&worker).1);
    frame(vec![
        key(egui::Key::S, true, true, egui::Modifiers::NONE),
        egui::Event::Text("s".into()),
    ]);
    assert!(inspect(&worker).1);
    frame(vec![key(egui::Key::S, false, false, egui::Modifiers::NONE)]);

    frame(vec![
        key(egui::Key::F, true, false, egui::Modifiers::NONE),
        egui::Event::Text("f".into()),
    ]);
    assert!(inspect(&worker).0);
    frame(vec![key(egui::Key::F, false, false, ctrl)]);
    assert!(!inspect(&worker).0);
    frame(vec![
        key(egui::Key::F, true, false, ctrl),
        egui::Event::Text("f".into()),
    ]);
    assert!(!inspect(&worker).0);
    frame(vec![key(egui::Key::F, false, false, egui::Modifiers::NONE)]);
    frame(vec![
        key(egui::Key::F, true, false, egui::Modifiers::NONE),
        egui::Event::Text("f".into()),
    ]);
    assert!(inspect(&worker).0);
    frame(vec![egui::Event::WindowFocused(false)]);
    assert!(!inspect(&worker).0);
    worker.stop().unwrap();
}

#[test]
fn shift_wheel_adjusts_live_source_without_panning() {
    use std::sync::mpsc;

    let source = r#"<circuit version="1.0.0">
<item itemtype="VoltSource" CircId="Adj-1" Pos="0,0" />
<item itemtype="Resistor" CircId="R-1" Pos="80,16" Resistance="1000 Ω" />
<item itemtype="Ground" CircId="G-1" Pos="120,16" />
<item itemtype="Connector" CircId="c1" startpinid="Adj-1-outPin" endpinid="R-1-lPin" pointList="28,16,64,16" />
<item itemtype="Connector" CircId="c2" startpinid="R-1-rPin" endpinid="G-1-Gnd" pointList="96,16,120,16" />
</circuit>"#;
    let ctx = egui::Context::default();
    let mut canvas = Canvas::new();
    canvas
        .load_circ1(source, Some("source.sim1".into()))
        .unwrap();
    canvas.set_center(0.0, 0.0);
    let mut worker = Worker::start(source.into(), "source.sim1".into(), ctx.clone(), None).unwrap();
    worker.pause().unwrap();
    let (sender, receiver) = mpsc::channel();
    worker
        .inspect(move |canvas| sender.send(canvas.viewport().center()).unwrap())
        .unwrap();
    let worker_center = receiver.recv_timeout(Duration::from_secs(10)).unwrap();
    let mut frame = |events| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(320.0, 240.0),
            )),
            events,
            ..Default::default()
        };
        let mut knob = egui::Pos2::ZERO;
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let size = ui.available_size();
                canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                let p = canvas.viewport().map_from_circuit(Point::new(0.0, -8.0));
                knob = rect.min + egui::vec2(p.x as f32, p.y as f32);
                canvas_input::canvas_input(&mut canvas, ui, &response, Some(&worker)).unwrap();
            });
        });
        (knob, canvas.viewport().center())
    };
    let (knob, center) = frame(Vec::new());
    frame(vec![egui::Event::PointerMoved(knob)]);
    let shift = egui::Modifiers {
        shift: true,
        ..Default::default()
    };
    let (_, after) = frame(vec![
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, -2.0),
            modifiers: shift,
        },
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -1.0),
            modifiers: shift,
        },
    ]);
    assert_eq!(after, center);
    let (sender, receiver) = mpsc::channel();
    worker
        .inspect(move |canvas| {
            sender
                .send((
                    canvas.scene().item_by_id("Adj-1").unwrap().source_value(),
                    canvas.pin_voltage("R-1-lPin"),
                ))
                .unwrap();
        })
        .unwrap();
    let (value, voltage) = receiver.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!((value - 4.85).abs() < 1e-8, "source value: {value}");
    assert!(
        (voltage.unwrap() - 5.0).abs() < 0.01,
        "voltage: {voltage:?}"
    );

    frame(vec![egui::Event::PointerMoved(egui::pos2(20.0, 20.0))]);
    let (_, after_empty) = frame(vec![egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: egui::vec2(0.0, -1.0),
        modifiers: shift,
    }]);
    assert_eq!(after_empty, center);
    let (sender, receiver) = mpsc::channel();
    worker
        .inspect(move |canvas| sender.send(canvas.viewport().center()).unwrap())
        .unwrap();
    assert_eq!(
        receiver.recv_timeout(Duration::from_secs(10)).unwrap(),
        worker_center
    );

    worker.resume().unwrap();
    frame(vec![egui::Event::PointerMoved(knob)]);
    frame(vec![egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: egui::vec2(-1.0, 0.0),
        modifiers: shift,
    }]);
    let (sender, receiver) = mpsc::channel();
    worker
        .inspect(move |canvas| {
            sender
                .send((
                    canvas.scene().item_by_id("Adj-1").unwrap().source_value(),
                    canvas.pin_voltage("R-1-lPin"),
                ))
                .unwrap();
        })
        .unwrap();
    let (value, voltage) = receiver.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!((value - 4.8).abs() < 1e-8, "source value: {value}");
    assert!((voltage.unwrap() - 4.8).abs() < 0.01);
    worker.stop().unwrap();
}
