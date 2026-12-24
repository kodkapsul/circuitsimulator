use std::collections::HashSet;

use cs_engine::canvas::events::{BUTTON_LEFT, KEY_ESCAPE, MOD_SHIFT};
use cs_engine::canvas::scene::{HitTarget, Part};
use cs_engine::canvas::{Canvas, CursorKind, Point};
use eframe::egui;

use crate::peripheral_monitor::{self, MonitorPort};
use crate::simulation::{Key as SimulationKey, Pointer, Worker};

#[derive(Default)]
pub(super) struct KeyboardInput {
    pub(super) focused: bool,
    held: HashSet<egui::Key>,
}

/// Basma ve bırakma arasındaki hedefi saklar; imleç tuval dışına çıksa da işlem tamamlanır.
pub(super) struct EditorPointer {
    origin: egui::Pos2,
    scene: Point,
    last: Point,
    pub(super) target: EditorTarget,
    moving: bool,
}

#[derive(Clone, Copy)]
pub(super) enum EditorTarget {
    Component { interacting: bool },
    Label,
    Wire,
    Band,
    Draft,
    ExposedSelection,
    ExposedCancel,
    BoardLayout,
}

pub(super) fn inspect_double_click(
    canvas: &mut Canvas,
    response: &egui::Response,
    enabled: bool,
) -> bool {
    if !enabled || !response.double_clicked_by(egui::PointerButton::Primary) {
        return false;
    }
    let Some(pos) = response.interact_pointer_pos() else {
        return false;
    };
    let local = pos - response.rect.min;
    let scene = canvas
        .viewport()
        .map_to_circuit(Point::new(f64::from(local.x), f64::from(local.y)));
    let index = match canvas.scene().hit_top(scene) {
        Some(HitTarget::Body { index })
        | Some(HitTarget::Label { index, .. })
        | Some(HitTarget::Pin { index, .. }) => Some(index),
        _ => None,
    };
    if let Some(index) = index {
        canvas.scene_mut().select_only(index);
        true
    } else {
        false
    }
}

pub(super) fn select_on_click(canvas: &mut Canvas, response: &egui::Response, enabled: bool) {
    if !enabled || !response.clicked_by(egui::PointerButton::Primary) {
        return;
    }
    response.request_focus();
    let Some(pos) = response.interact_pointer_pos() else {
        return;
    };
    let local = pos - response.rect.min;
    let scene = canvas
        .viewport()
        .map_to_circuit(Point::new(f64::from(local.x), f64::from(local.y)));
    match canvas.scene().hit_top(scene) {
        Some(HitTarget::Body { index })
        | Some(HitTarget::Label { index, .. })
        | Some(HitTarget::Pin { index, .. }) => {
            if !canvas.scene().items()[index].selected {
                canvas.scene_mut().select_only(index);
            }
        }
        Some(HitTarget::Wire { index, .. }) => {
            if !canvas.scene().wires()[index].selected {
                canvas.scene_mut().select_only_wire(index);
            }
        }
        None => {
            canvas.scene_mut().clear_selection();
        }
    }
}

pub(super) fn serial_monitor_on_click(
    canvas: &Canvas,
    response: &egui::Response,
    enabled: bool,
) -> Option<MonitorPort> {
    if !enabled || !response.clicked_by(egui::PointerButton::Primary) {
        return None;
    }
    let local = response.interact_pointer_pos()? - response.rect.min;
    let scene = canvas
        .viewport()
        .map_to_circuit(Point::new(f64::from(local.x), f64::from(local.y)));
    let HitTarget::Body { index } = canvas.scene().hit_top(scene)? else {
        return None;
    };
    let item = &canvas.scene().items()[index];
    if matches!(item.kind, Part::SerialTerm(_) | Part::SerialPort(_))
        && item.kind.hit_interactive(item.map_scene(scene))
    {
        peripheral_monitor::ports_for(canvas, &item.id)
            .into_iter()
            .next()
    } else {
        None
    }
}

/// Odak kaybında taslağı iptal eder, başlamış taşıma/yerleşim hareketini tamamlar.
pub(super) fn finish_editor_pointer(
    canvas: &mut Canvas,
    pointer: &mut Option<EditorPointer>,
) -> bool {
    if canvas.scene().drawing() {
        *pointer = None;
        canvas.mouse_cancel();
        return true;
    }
    let Some(pointer) = pointer.take() else {
        return false;
    };
    if pointer.moving || matches!(pointer.target, EditorTarget::BoardLayout) {
        canvas
            .mouse_release(BUTTON_LEFT, pointer.last.x, pointer.last.y, 0)
            .history
    } else {
        if matches!(
            pointer.target,
            EditorTarget::Component { interacting: true }
        ) {
            canvas.mouse_cancel();
        }
        false
    }
}

fn begin_editor_drag(canvas: &mut Canvas, pointer: &EditorPointer) -> bool {
    match pointer.target {
        EditorTarget::Component { .. } => canvas.begin_component_move(pointer.scene),
        EditorTarget::Label => canvas.begin_label_move(pointer.scene),
        EditorTarget::Wire => {
            let Some(HitTarget::Wire { index, .. }) = canvas.scene().hit_top(pointer.scene) else {
                return false;
            };
            if !canvas.scene().wires()[index].selected {
                canvas.scene_mut().select_only_wire(index);
            }
            let origin = canvas.viewport().map_from_circuit(pointer.scene);
            canvas.mouse_press(BUTTON_LEFT, origin.x, origin.y, 0);
            true
        }
        EditorTarget::Band => {
            canvas.scene_mut().clear_selection();
            let origin = canvas.viewport().map_from_circuit(pointer.scene);
            canvas.mouse_press(BUTTON_LEFT, origin.x, origin.y, 0);
            canvas.banding()
        }
        EditorTarget::Draft
        | EditorTarget::ExposedSelection
        | EditorTarget::ExposedCancel
        | EditorTarget::BoardLayout => false,
    }
}

pub(super) fn editor_pointer_input(
    canvas: &mut Canvas,
    ui: &egui::Ui,
    response: &egui::Response,
    pointer: &mut Option<EditorPointer>,
    enabled: bool,
) -> (bool, bool) {
    if !enabled {
        return (finish_editor_pointer(canvas, pointer), false);
    }
    let mut changed = false;
    let mut consumed = false;
    let mut request_focus = false;
    // ui.input kapanışı context kilidini tuttuğundan odağı kilit dışında sorgula.
    let canvas_has_focus = response.has_focus() || !ui.ctx().wants_keyboard_input();
    ui.input(|input| {
        for event in &input.events {
            match event {
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers,
                    ..
                } if pointer.is_none() && response.hovered() && response.rect.contains(*pos) => {
                    let local = *pos - response.rect.min;
                    let item = Point::new(f64::from(local.x), f64::from(local.y));
                    let scene = canvas.viewport().map_to_circuit(item);
                    let mods = if modifiers.shift { MOD_SHIFT } else { 0 };
                    if canvas.is_linking_exposed() {
                        changed |= canvas
                            .mouse_press(BUTTON_LEFT, item.x, item.y, mods)
                            .history;
                        *pointer = Some(EditorPointer {
                            origin: *pos,
                            scene,
                            last: item,
                            target: EditorTarget::ExposedSelection,
                            moving: false,
                        });
                        request_focus = true;
                        consumed = true;
                        continue;
                    }
                    if canvas.is_board_layout() {
                        canvas.mouse_press(BUTTON_LEFT, item.x, item.y, mods);
                        *pointer = Some(EditorPointer {
                            origin: *pos,
                            scene,
                            last: item,
                            target: EditorTarget::BoardLayout,
                            moving: false,
                        });
                        request_focus = true;
                        consumed = true;
                        continue;
                    }
                    let drawing = canvas.scene().drawing();
                    let hit = canvas.scene().hit_top(scene);
                    let group_node = matches!(&hit, Some(HitTarget::Body { index })
                        if canvas.scene().items()[*index].is_node()
                            && canvas.scene().items()[*index].selected
                            && canvas.scene().selected_count() > 1);
                    let start_wire = match &hit {
                        Some(HitTarget::Pin { pin, .. }) => !pin.unused,
                        Some(HitTarget::Body { index }) => {
                            canvas.scene().items()[*index].is_node()
                                && !modifiers.shift
                                && !group_node
                        }
                        _ => false,
                    };
                    let target = if drawing || start_wire {
                        request_focus = true;
                        if !drawing {
                            canvas.scene_mut().clear_selection();
                            if !canvas.begin_wire_from(scene) {
                                continue;
                            }
                        } else {
                            canvas.mouse_move(item.x, item.y, 0, mods);
                            if canvas.scene().wire_target(scene).is_some() {
                                changed |= canvas.complete_wire_at(scene, modifiers.shift).history;
                            } else {
                                changed |= canvas
                                    .mouse_press(BUTTON_LEFT, item.x, item.y, mods)
                                    .history;
                            }
                        }
                        consumed = true;
                        Some(EditorTarget::Draft)
                    } else {
                        match hit {
                            Some(HitTarget::Body { .. }) => Some(EditorTarget::Component {
                                interacting: canvas.mouse_press_interactive(scene),
                            }),
                            Some(HitTarget::Label { .. }) => Some(EditorTarget::Label),
                            Some(HitTarget::Wire { .. }) => Some(EditorTarget::Wire),
                            None => {
                                request_focus = true;
                                Some(EditorTarget::Band)
                            }
                            _ => None,
                        }
                    };
                    if let Some(target) = target {
                        *pointer = Some(EditorPointer {
                            origin: *pos,
                            scene,
                            last: item,
                            target,
                            moving: false,
                        });
                    }
                }
                egui::Event::PointerMoved(pos) if pointer.is_some() => {
                    let state = pointer.as_mut().expect("pointer is captured");
                    let local = *pos - response.rect.min;
                    state.last = Point::new(f64::from(local.x), f64::from(local.y));
                    if matches!(state.target, EditorTarget::BoardLayout) {
                        canvas.mouse_move(state.last.x, state.last.y, BUTTON_LEFT, 0);
                        state.moving |= *pos != state.origin;
                        consumed = true;
                        continue;
                    }
                    if matches!(
                        state.target,
                        EditorTarget::ExposedSelection | EditorTarget::ExposedCancel
                    ) {
                        consumed = true;
                        continue;
                    }
                    if matches!(state.target, EditorTarget::Draft) {
                        if canvas.scene().drawing() {
                            let mods = if input.modifiers.shift { MOD_SHIFT } else { 0 };
                            canvas.mouse_move(state.last.x, state.last.y, 0, mods);
                        }
                        continue;
                    }
                    if !state.moving && pos.distance(state.origin) >= 6.0 {
                        state.moving = begin_editor_drag(canvas, state);
                    }
                    if state.moving {
                        canvas.mouse_move(state.last.x, state.last.y, BUTTON_LEFT, 0);
                        if matches!(state.target, EditorTarget::Band | EditorTarget::Label) {
                            consumed = true;
                        }
                        if !matches!(state.target, EditorTarget::Band) {
                            changed = true;
                        }
                    }
                }
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers,
                    ..
                } if pointer
                    .as_ref()
                    .is_some_and(|state| !matches!(state.target, EditorTarget::ExposedCancel)) =>
                {
                    let mut state = pointer.take().expect("pointer is captured");
                    if matches!(state.target, EditorTarget::BoardLayout) {
                        let local = *pos - response.rect.min;
                        let x = f64::from(local.x);
                        let y = f64::from(local.y);
                        canvas.mouse_move(x, y, BUTTON_LEFT, 0);
                        changed |= canvas.mouse_release(BUTTON_LEFT, x, y, 0).history;
                        consumed = true;
                        continue;
                    }
                    if matches!(state.target, EditorTarget::ExposedSelection) {
                        consumed = true;
                        continue;
                    }
                    if matches!(state.target, EditorTarget::Draft) {
                        let local = *pos - response.rect.min;
                        let mods = if modifiers.shift { MOD_SHIFT } else { 0 };
                        changed |= canvas
                            .mouse_release(
                                BUTTON_LEFT,
                                f64::from(local.x),
                                f64::from(local.y),
                                mods,
                            )
                            .history;
                        consumed = true;
                        continue;
                    }
                    if !state.moving && pos.distance(state.origin) >= 6.0 {
                        state.moving = begin_editor_drag(canvas, &state);
                    }
                    if state.moving
                        || matches!(state.target, EditorTarget::Component { interacting: true })
                    {
                        let local = *pos - response.rect.min;
                        if state.moving {
                            canvas.mouse_move(
                                f64::from(local.x),
                                f64::from(local.y),
                                BUTTON_LEFT,
                                0,
                            );
                        }
                        canvas.mouse_release(
                            BUTTON_LEFT,
                            f64::from(local.x),
                            f64::from(local.y),
                            0,
                        );
                        if matches!(state.target, EditorTarget::Band | EditorTarget::Label) {
                            consumed = true;
                        }
                        if !matches!(state.target, EditorTarget::Band) {
                            changed = true;
                        }
                    }
                }
                egui::Event::PointerGone | egui::Event::WindowFocused(false) => {
                    changed |= finish_editor_pointer(canvas, pointer);
                }
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Secondary,
                    pressed: true,
                    ..
                } if canvas.is_linking_exposed()
                    && pointer.is_none()
                    && response.hovered()
                    && response.rect.contains(*pos) =>
                {
                    canvas.stop_linking();
                    let local = *pos - response.rect.min;
                    let item = Point::new(f64::from(local.x), f64::from(local.y));
                    *pointer = Some(EditorPointer {
                        origin: *pos,
                        scene: canvas.viewport().map_to_circuit(item),
                        last: item,
                        target: EditorTarget::ExposedCancel,
                        moving: false,
                    });
                    consumed = true;
                }
                egui::Event::PointerButton {
                    button: egui::PointerButton::Secondary,
                    pressed: false,
                    ..
                } if pointer
                    .as_ref()
                    .is_some_and(|state| matches!(state.target, EditorTarget::ExposedCancel)) =>
                {
                    *pointer = None;
                    consumed = true;
                }
                egui::Event::Key {
                    key: egui::Key::Escape,
                    pressed: true,
                    ..
                } if canvas.is_board_layout() && canvas_has_focus => {
                    let captured = pointer
                        .as_ref()
                        .map(|state| (state.origin, state.scene, state.last));
                    changed |= finish_editor_pointer(canvas, pointer);
                    changed |= canvas.key_press(KEY_ESCAPE, 0).history;
                    if let Some((origin, scene, last)) = captured {
                        *pointer = Some(EditorPointer {
                            origin,
                            scene,
                            last,
                            target: EditorTarget::ExposedSelection,
                            moving: false,
                        });
                    }
                    consumed = true;
                }
                egui::Event::Key {
                    key: egui::Key::R,
                    pressed: true,
                    repeat: false,
                    modifiers,
                    ..
                } if canvas.is_board_layout()
                    && canvas_has_focus
                    && pointer.is_none()
                    && !modifiers.command
                    && !modifiers.ctrl
                    && !modifiers.alt =>
                {
                    changed |= canvas.rotate_cw().history;
                    consumed = true;
                }
                egui::Event::Key {
                    key: egui::Key::Escape,
                    pressed: true,
                    ..
                } if canvas.is_linking_exposed() && canvas_has_focus => {
                    canvas.stop_linking();
                    *pointer = None;
                    consumed = true;
                }
                egui::Event::Key {
                    key: egui::Key::Escape,
                    pressed: true,
                    ..
                } if pointer
                    .as_ref()
                    .is_some_and(|state| matches!(state.target, EditorTarget::Band)) =>
                {
                    canvas.mouse_cancel();
                    *pointer = None;
                    consumed = true;
                }
                egui::Event::Key {
                    key: egui::Key::Escape,
                    pressed: true,
                    ..
                } if canvas.scene().drawing() => {
                    canvas.key_press(KEY_ESCAPE, 0);
                    *pointer = None;
                    changed = true;
                    consumed = true;
                }
                _ => {}
            }
        }
        if canvas.scene().drawing() {
            if let Some(pos) = input
                .pointer
                .hover_pos()
                .filter(|pos| response.rect.contains(*pos))
            {
                let local = pos - response.rect.min;
                let mods = if input.modifiers.shift { MOD_SHIFT } else { 0 };
                canvas.mouse_move(f64::from(local.x), f64::from(local.y), 0, mods);
            }
        }
    });
    if request_focus {
        response.request_focus();
    }
    if (canvas.scene().drawing() || canvas.is_linking_exposed()) && response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
    } else if pointer
        .as_ref()
        .is_some_and(|state| state.moving && matches!(state.target, EditorTarget::Label))
    {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    } else if pointer
        .as_ref()
        .is_some_and(|state| state.moving && matches!(state.target, EditorTarget::Wire))
    {
        let icon = match canvas.cursor() {
            CursorKind::SplitH => egui::CursorIcon::ResizeHorizontal,
            CursorKind::SplitV => egui::CursorIcon::ResizeVertical,
            CursorKind::SizeAll => egui::CursorIcon::Move,
            _ => egui::CursorIcon::Default,
        };
        ui.ctx().set_cursor_icon(icon);
    } else if response.hovered() {
        if let Some(pos) = response.hover_pos() {
            let local = pos - response.rect.min;
            let scene = canvas
                .viewport()
                .map_to_circuit(Point::new(f64::from(local.x), f64::from(local.y)));
            let icon = match canvas.scene().hit_top(scene) {
                Some(HitTarget::Pin { pin, .. }) if !pin.unused => {
                    Some(egui::CursorIcon::Crosshair)
                }
                Some(HitTarget::Body { index }) if canvas.scene().items()[index].is_node() => {
                    Some(egui::CursorIcon::Crosshair)
                }
                Some(HitTarget::Wire { .. }) => Some(egui::CursorIcon::Grab),
                Some(HitTarget::Label { .. }) => Some(egui::CursorIcon::Grab),
                _ => None,
            };
            if let Some(icon) = icon {
                ui.ctx().set_cursor_icon(icon);
            }
        }
    }
    (changed, consumed)
}

pub(super) fn delete_on_key(
    canvas: &mut Canvas,
    ui: &egui::Ui,
    response: &egui::Response,
    enabled: bool,
) -> bool {
    if enabled
        && response.has_focus()
        && ui.input(|input| {
            input.key_pressed(egui::Key::Delete) || input.key_pressed(egui::Key::Backspace)
        })
    {
        return canvas.delete_selected().history;
    }
    false
}

pub(super) fn canvas_input(
    canvas: &mut Canvas,
    ui: &egui::Ui,
    response: &egui::Response,
    worker: Option<&Worker>,
) -> Result<(), String> {
    if response.dragged_by(egui::PointerButton::Middle) {
        let delta = response.drag_delta();
        let center = canvas.viewport().center();
        let zoom = canvas.viewport().zoom();
        canvas.set_center(
            center.x - f64::from(delta.x) / zoom,
            center.y - f64::from(delta.y) / zoom,
        );
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    }

    let Some(pointer) = response.hover_pos() else {
        return Ok(());
    };
    let anchor = pointer - response.rect.min;
    ui.input(|input| {
        for event in &input.events {
            let egui::Event::MouseWheel {
                unit,
                delta,
                modifiers,
            } = event
            else {
                continue;
            };
            let scale = match unit {
                egui::MouseWheelUnit::Point => 1.0,
                egui::MouseWheelUnit::Line => 24.0,
                egui::MouseWheelUnit::Page => response.rect.height(),
            };
            let raw_delta = *delta;
            let delta = raw_delta * scale;
            if modifiers.command || modifiers.ctrl || modifiers.mac_cmd {
                let factor = 2f64.powf(f64::from(delta.y) * 5.0 / 700.0);
                canvas.zoom_by(factor, Point::new(f64::from(anchor.x), f64::from(anchor.y)));
            } else if let Some(worker) = worker.filter(|_| modifiers.shift) {
                let amount = if raw_delta.y.abs() >= raw_delta.x.abs() {
                    raw_delta.y
                } else {
                    raw_delta.x
                };
                let amount = match unit {
                    egui::MouseWheelUnit::Point => amount,
                    egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => amount * 120.0,
                };
                let scene = canvas
                    .viewport()
                    .map_to_circuit(Point::new(f64::from(anchor.x), f64::from(anchor.y)));
                if amount != 0.0 {
                    worker.wheel(scene, f64::from(amount))?;
                }
            } else if !input.pointer.button_down(egui::PointerButton::Middle) {
                let center = canvas.viewport().center();
                let zoom = canvas.viewport().zoom();
                canvas.set_center(center.x, center.y - f64::from(delta.y) / zoom);
            }
        }
        Ok(())
    })
}

pub(super) fn pointer_input(
    canvas: &Canvas,
    ui: &egui::Ui,
    response: &egui::Response,
    captured: &mut bool,
    worker: &Worker,
) -> Result<(), String> {
    let focus_canvas = !*captured
        && response.hovered()
        && ui.input(|input| {
            input.events.iter().any(|event| {
                matches!(
                    event,
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        ..
                    } if response.rect.contains(*pos)
                )
            })
        });
    if focus_canvas {
        response.request_focus();
    }
    ui.input(|input| {
        for event in &input.events {
            match event {
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    ..
                } if !*captured && response.hovered() && response.rect.contains(*pos) => {
                    let local = *pos - response.rect.min;
                    let scene = canvas
                        .viewport()
                        .map_to_circuit(Point::new(f64::from(local.x), f64::from(local.y)));
                    worker.pointer(Pointer::Press(scene))?;
                    *captured = true;
                }
                egui::Event::PointerMoved(pos) if *captured => {
                    let local = *pos - response.rect.min;
                    let scene = canvas
                        .viewport()
                        .map_to_circuit(Point::new(f64::from(local.x), f64::from(local.y)));
                    worker.pointer(Pointer::Move(scene))?;
                }
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    ..
                } if *captured => {
                    let local = *pos - response.rect.min;
                    let scene = canvas
                        .viewport()
                        .map_to_circuit(Point::new(f64::from(local.x), f64::from(local.y)));
                    worker.pointer(Pointer::Release(scene))?;
                    *captured = false;
                }
                egui::Event::PointerGone | egui::Event::WindowFocused(false) if *captured => {
                    worker.pointer(Pointer::Cancel)?;
                    *captured = false;
                }
                _ => {}
            }
        }
        Ok(())
    })
}

pub(super) fn keyboard_input(
    ui: &egui::Ui,
    response: &egui::Response,
    keyboard: &mut KeyboardInput,
    worker: &Worker,
) -> Result<(), String> {
    let has_focus = response.has_focus();
    ui.input(|input| {
        let focused = has_focus
            && !input
                .events
                .iter()
                .any(|event| matches!(event, egui::Event::WindowFocused(false)));
        if !focused {
            if keyboard.focused {
                worker.release_keys()?;
                keyboard.held.clear();
                keyboard.focused = false;
            }
            return Ok(());
        }
        keyboard.focused = true;
        for (index, event) in input.events.iter().enumerate() {
            let egui::Event::Key {
                key,
                physical_key,
                pressed,
                repeat,
                modifiers,
            } = event
            else {
                continue;
            };
            let identity = physical_key.unwrap_or(*key);
            // Keep these IDs outside Qt key codes and Unicode scalar values.
            let code = 0x0200_0000 + identity as i32;
            if *pressed {
                if *repeat
                    || modifiers.ctrl
                    || modifiers.alt
                    || modifiers.command
                    || modifiers.mac_cmd
                {
                    continue;
                }
                let Some(egui::Event::Text(text)) = input.events.get(index + 1) else {
                    continue;
                };
                let mut chars = text.chars();
                let Some(ch) = chars.next().filter(|ch| !ch.is_control()) else {
                    continue;
                };
                if chars.next().is_none() && keyboard.held.insert(identity) {
                    worker.key(SimulationKey::Press { code, ch })?;
                }
            } else if keyboard.held.remove(&identity) {
                worker.key(SimulationKey::Release { code })?;
            }
        }
        Ok(())
    })
}

pub(super) fn canvas_coordinates(canvas: &Canvas, rect: egui::Rect, pos: egui::Pos2) -> Point {
    let local = pos - rect.min;
    canvas
        .viewport()
        .map_to_circuit(Point::new(f64::from(local.x), f64::from(local.y)))
}
