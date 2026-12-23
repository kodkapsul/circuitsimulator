use std::collections::HashSet;

use cs_engine::canvas::Canvas;
use cs_engine::package;
use cs_engine::package::PkgPin;
use eframe::egui;

const MAX_SIDE_PINS: usize = 127;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Footprint {
    Dip8,
    Dip14,
    Dip16,
    Dip20,
    Dip24,
    Dip28,
    Dip40,
    Logic,
}

impl Footprint {
    pub const ALL: [Self; 8] = [
        Self::Dip8,
        Self::Dip14,
        Self::Dip16,
        Self::Dip20,
        Self::Dip24,
        Self::Dip28,
        Self::Dip40,
        Self::Logic,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Dip8 => "DIP-8",
            Self::Dip14 => "DIP-14",
            Self::Dip16 => "DIP-16",
            Self::Dip20 => "DIP-20",
            Self::Dip24 => "DIP-24",
            Self::Dip28 => "DIP-28",
            Self::Dip40 => "DIP-40",
            Self::Logic => "Logic Symbol (4 In, 2 Out)",
        }
    }

    fn dip(self) -> Option<(usize, i32)> {
        match self {
            Self::Dip8 => Some((8, 4)),
            Self::Dip14 => Some((14, 4)),
            Self::Dip16 => Some((16, 4)),
            Self::Dip20 => Some((20, 4)),
            Self::Dip24 => Some((24, 6)),
            Self::Dip28 => Some((28, 6)),
            Self::Dip40 => Some((40, 6)),
            Self::Logic => None,
        }
    }

    pub fn apply(
        self,
        canvas: &mut Canvas,
        uid: &str,
        simulation_active: bool,
    ) -> Result<bool, String> {
        if simulation_active || canvas.sim_running() {
            return Err("Stop the simulation before changing the package footprint.".into());
        }
        let current = canvas
            .scene()
            .package_ref(uid)
            .ok_or_else(|| format!("Package '{uid}' no longer exists."))?;
        let inputs = ["A", "B", "C", "D"];
        let outputs = ["Y1", "Y2"];
        let top = ["VCC"];
        let bottom = ["GND"];
        let expected = if let Some((count, width)) = self.dip() {
            package::generate_dip_footprint(self.label(), count, Some(width))
        } else {
            package::generate_ls_footprint("LS", &inputs, &outputs, &top, &bottom)
        };
        if *current == expected {
            return Ok(false);
        }
        let change = if let Some((count, width)) = self.dip() {
            canvas.set_package_footprint_dip(uid, self.label(), count, Some(width))
        } else {
            canvas.set_package_footprint_ls(uid, "LS", &inputs, &outputs, &top, &bottom)
        };
        if !change.history {
            return Err(format!("Cannot update package '{uid}'."));
        }
        Ok(true)
    }
}

pub struct PinEditor {
    uid: String,
    original: PkgPin,
    pin: PkgPin,
    error: Option<String>,
}

impl PinEditor {
    pub fn new(canvas: &Canvas, uid: String, pin_id: &str) -> Result<Self, String> {
        let pin = canvas
            .get_package_pin(&uid, pin_id)
            .ok_or_else(|| format!("Package pin '{uid}-{pin_id}' no longer exists."))?;
        Ok(Self {
            uid,
            original: pin.clone(),
            pin,
            error: None,
        })
    }

    fn apply(
        &self,
        canvas: &mut Canvas,
        simulation_active: bool,
        delete: bool,
    ) -> Result<bool, String> {
        if simulation_active || canvas.sim_running() {
            return Err("Stop the simulation before changing package pins.".into());
        }
        let package = canvas
            .scene()
            .package_ref(&self.uid)
            .ok_or_else(|| format!("Package '{}' no longer exists.", self.uid))?;
        let current = package
            .find_pin(&self.original.id)
            .ok_or_else(|| format!("Pin '{}' no longer exists.", self.original.id))?;
        if current != &self.original {
            return Err("The pin changed while the editor was open. Reopen the editor.".into());
        }
        if !delete {
            if self.pin.id.is_empty()
                || (self.pin.id != self.original.id
                    && !self
                        .pin
                        .id
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-'))
            {
                return Err(
                    "The pin ID must contain only letters, numbers, underscores and hyphens."
                        .into(),
                );
            }
            if self.pin.id != self.original.id && package.find_pin(&self.pin.id).is_some() {
                return Err(format!("Pin '{}' already exists.", self.pin.id));
            }
            if self
                .pin
                .label
                .chars()
                .any(|c| matches!(c, ';' | '=' | '&' | '<' | '>' | '"' | '\n' | '\r'))
            {
                return Err("The label cannot contain ; = & < > \" or line breaks.".into());
            }
            if package.pins.iter().any(|pin| {
                pin.id != self.original.id && pin.xpos == self.pin.xpos && pin.ypos == self.pin.ypos
            }) {
                return Err("Another pin already occupies that position.".into());
            }
            if self.pin == self.original {
                return Ok(false);
            }
            if package::parse_package_pins(&package::package_pins_to_prop(std::slice::from_ref(
                &self.pin,
            ))) != [self.pin.clone()]
            {
                return Err("The pin contains values that cannot be saved unchanged. Check the label and type.".into());
            }
        }
        let change = if delete {
            canvas.remove_package_pin(&self.uid, &self.original.id)
        } else {
            canvas.update_package_pin(&self.uid, &self.original.id, self.pin.clone())
        };
        if !change.history {
            return Err(format!("Cannot update pin '{}'.", self.original.id));
        }
        Ok(true)
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        canvas: &mut Canvas,
        simulation_active: bool,
    ) -> Option<bool> {
        let mut save = false;
        let mut delete = false;
        let mut cancel = false;
        egui::Modal::new(egui::Id::new("edit_package_pin")).show(ctx, |ui| {
            ui.heading("Edit package pin");
            ui.label(format!("{} / {}", self.uid, self.original.id));
            egui::Grid::new("package_pin_fields").show(ui, |ui| {
                ui.label("ID");
                ui.text_edit_singleline(&mut self.pin.id);
                ui.end_row();
                ui.label("Label");
                ui.text_edit_singleline(&mut self.pin.label);
                ui.end_row();
                ui.label("Type");
                egui::ComboBox::from_id_salt("package_pin_type")
                    .selected_text(if self.pin.pin_type.is_empty() {
                        "Normal"
                    } else {
                        &self.pin.pin_type
                    })
                    .show_ui(ui, |ui| {
                        for (value, label) in [
                            ("", "Normal"),
                            ("inv", "Inverted"),
                            ("nc", "Unused"),
                            ("bus", "Bus"),
                            ("nul", "Null"),
                            ("rst", "Reset"),
                            ("!rst", "Active-high reset"),
                        ] {
                            ui.selectable_value(&mut self.pin.pin_type, value.to_owned(), label);
                        }
                    });
                ui.end_row();
                ui.label("Angle");
                egui::ComboBox::from_id_salt("package_pin_angle")
                    .selected_text(self.pin.angle.to_string())
                    .show_ui(ui, |ui| {
                        for value in [0, 90, 180, 270] {
                            ui.selectable_value(&mut self.pin.angle, value, value.to_string());
                        }
                    });
                ui.end_row();
                ui.label("Length");
                ui.add(egui::DragValue::new(&mut self.pin.length).range(1..=128));
                ui.end_row();
                ui.label("Space");
                ui.add(egui::DragValue::new(&mut self.pin.space).range(0..=128));
                ui.end_row();
                ui.label("Position X / Y");
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut self.pin.xpos).range(-500..=500));
                    ui.add(egui::DragValue::new(&mut self.pin.ypos).range(-500..=500));
                });
                ui.end_row();
            });
            ui.label("Deleting or renaming a pin removes its connected wires. Undo restores them.");
            if let Some(error) = &self.error {
                ui.label(format!("Error: {error}"));
            }
            ui.horizontal(|ui| {
                delete = ui.button("Delete Pin").clicked();
                cancel = ui.button("Cancel").clicked();
                save = ui.button("Save").clicked();
            });
        });
        if cancel {
            return Some(false);
        }
        if save || delete {
            match self.apply(canvas, simulation_active, delete) {
                Ok(changed) => return Some(changed),
                Err(error) => self.error = Some(error),
            }
        }
        None
    }
}

pub struct PinGenerator {
    uid: String,
    left: usize,
    right: usize,
    top: usize,
    bottom: usize,
    prefix: String,
    start: usize,
    clear: bool,
    error: Option<String>,
}

impl PinGenerator {
    pub fn new(uid: String) -> Self {
        Self {
            uid,
            left: 4,
            right: 4,
            top: 0,
            bottom: 0,
            prefix: "pin".into(),
            start: 1,
            clear: true,
            error: None,
        }
    }

    fn apply(&self, canvas: &mut Canvas, simulation_active: bool) -> Result<bool, String> {
        if simulation_active || canvas.sim_running() {
            return Err("Stop the simulation before changing package pins.".into());
        }
        let package = canvas
            .scene()
            .package_ref(&self.uid)
            .ok_or_else(|| format!("Package '{}' no longer exists", self.uid))?;
        let counts = [self.left, self.right, self.top, self.bottom];
        if counts.iter().any(|count| *count > MAX_SIDE_PINS) {
            return Err(format!("Each side can have at most {MAX_SIDE_PINS} pins."));
        }
        if !self
            .prefix
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
        {
            return Err(
                "The pin prefix may contain only letters, numbers, underscores and hyphens.".into(),
            );
        }
        let total: usize = counts.iter().sum();
        let end = self
            .start
            .checked_add(total)
            .ok_or("Pin index is too large.")?;
        if !self.clear {
            for index in self.start..end {
                let id = format!("{}{index}", self.prefix);
                if package.find_pin(&id).is_some() {
                    return Err(format!(
                        "Pin '{id}' already exists. Change the prefix or start index."
                    ));
                }
            }
            let mut preview = package.clone();
            package::generate_pins(
                &mut preview,
                self.left,
                self.right,
                self.top,
                self.bottom,
                &self.prefix,
                self.start,
                false,
            );
            if (preview.width != package.width
                && package
                    .pins
                    .iter()
                    .any(|pin| pin.xpos == package.width * 8 + 8))
                || (preview.height != package.height
                    && package
                        .pins
                        .iter()
                        .any(|pin| pin.ypos == package.height * 8 + 8))
            {
                return Err("The new pins would resize the package and leave existing pins detached from its boundary. Replace the pins instead.".into());
            }
            let mut positions: HashSet<_> = package
                .pins
                .iter()
                .map(|pin| (pin.xpos, pin.ypos))
                .collect();
            for pin in preview.pins.iter().skip(package.pins.len()) {
                if !positions.insert((pin.xpos, pin.ypos)) {
                    return Err(format!(
                        "Pin '{}' would overlap an existing pin. Choose a different side or replace the pins.",
                        pin.id
                    ));
                }
            }
        }
        if total == 0 && (!self.clear || package.pins.is_empty()) {
            return Ok(false);
        }
        let change = canvas.generate_package_pins(
            &self.uid,
            self.left,
            self.right,
            self.top,
            self.bottom,
            &self.prefix,
            self.start,
            self.clear,
        );
        if !change.history {
            return Err(format!("Cannot update package '{}'.", self.uid));
        }
        Ok(true)
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        canvas: &mut Canvas,
        simulation_active: bool,
    ) -> Option<bool> {
        let mut apply = false;
        let mut cancel = false;
        egui::Modal::new(egui::Id::new("generate_package_pins")).show(ctx, |ui| {
            ui.heading("Generate package pins");
            ui.label(&self.uid);
            egui::Grid::new("package_pin_counts").show(ui, |ui| {
                for (label, value) in [
                    ("Left", &mut self.left),
                    ("Right", &mut self.right),
                    ("Top", &mut self.top),
                    ("Bottom", &mut self.bottom),
                ] {
                    ui.label(label);
                    ui.add(egui::DragValue::new(value).range(0..=MAX_SIDE_PINS));
                    ui.end_row();
                }
                ui.label("Prefix");
                ui.text_edit_singleline(&mut self.prefix);
                ui.end_row();
                ui.label("Start index");
                ui.add(egui::DragValue::new(&mut self.start).range(0..=1000));
                ui.end_row();
            });
            ui.checkbox(&mut self.clear, "Replace existing pins");
            ui.label("Replacing pins can remove wires connected to pins that no longer exist. You can undo the change.");
            if let Some(error) = &self.error {
                ui.label(format!("Error: {error}"));
            }
            ui.horizontal(|ui| {
                apply = ui.button("Generate").clicked();
                cancel = ui.button("Cancel").clicked();
            });
        });
        if cancel {
            return Some(false);
        }
        if apply {
            match self.apply(canvas, simulation_active) {
                Ok(changed) => return Some(changed),
                Err(error) => self.error = Some(error),
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn footprint_presets_are_saved_and_restore_wires_on_undo() {
        let mut canvas = Canvas::empty();
        let uid = canvas.scene_mut().add_subpackage(0.0, 0.0);
        canvas.generate_package_pins(&uid, 1, 0, 0, 0, "old", 1, true);
        let resistor = canvas.scene_mut().add_default_resistor(-80.0, 8.0);
        let old_pin = format!("{uid}-old1");
        let resistor_pin = format!("{resistor}-rPin");
        let a = canvas.scene().pin_scene(&old_pin).unwrap();
        let b = canvas.scene().pin_scene(&resistor_pin).unwrap();
        canvas
            .scene_mut()
            .connect_pins(&old_pin, a, &resistor_pin, b);
        canvas.mark_saved();
        assert!(Footprint::Dip8.apply(&mut canvas, &uid, true).is_err());
        assert!(!canvas.is_modified());
        assert!(Footprint::Dip8.apply(&mut canvas, &uid, false).unwrap());
        assert!(canvas.scene().wires().is_empty());
        canvas.undo();
        assert_eq!(canvas.scene().wires().len(), 1);
        canvas.redo();
        assert!(canvas.scene().wires().is_empty());
        canvas.mark_saved();
        assert!(!Footprint::Dip8.apply(&mut canvas, &uid, false).unwrap());
        assert!(!canvas.is_modified());
        for footprint in Footprint::ALL {
            footprint.apply(&mut canvas, &uid, false).unwrap();
            let package = canvas.scene().package_ref(&uid).unwrap();
            if let Some((count, width)) = footprint.dip() {
                assert_eq!(package.pins.len(), count);
                assert_eq!(package.width, width);
                assert!(!package.logic_symbol);
                assert!(package.find_pin("1").is_some());
                assert!(package.find_pin(&count.to_string()).is_some());
            } else {
                assert!(package.logic_symbol);
                for id in ["A", "B", "C", "D", "Y1", "Y2", "VCC", "GND"] {
                    assert!(package.find_pin(id).is_some());
                }
            }
            let mut reopened = Canvas::empty();
            reopened.load_circ1(&canvas.to_circ1(), None).unwrap();
            assert_eq!(reopened.scene().package_ref(&uid), Some(package));
        }
        assert!(
            Footprint::Dip8
                .apply(&mut canvas, "missing", false)
                .is_err()
        );
    }

    #[test]
    fn footprint_preserves_and_moves_compatible_wires() {
        let mut canvas = Canvas::empty();
        let uid = canvas.scene_mut().add_subpackage(0.0, 0.0);
        Footprint::Dip8.apply(&mut canvas, &uid, false).unwrap();
        let resistor = canvas.scene_mut().add_default_resistor(100.0, 8.0);
        let pin = format!("{uid}-8");
        let end = format!("{resistor}-lPin");
        let old_position = canvas.scene().pin_scene(&pin).unwrap();
        let end_position = canvas.scene().pin_scene(&end).unwrap();
        canvas
            .scene_mut()
            .connect_pins(&pin, old_position, &end, end_position);
        Footprint::Dip24.apply(&mut canvas, &uid, false).unwrap();
        let new_position = canvas.scene().pin_scene(&pin).unwrap();
        assert_ne!(old_position, new_position);
        assert_eq!(canvas.scene().wires().len(), 1);
        assert_eq!(
            canvas.scene().wires()[0].points.first(),
            Some(&new_position)
        );
        canvas.undo();
        assert_eq!(
            canvas.scene().wires()[0].points.first(),
            Some(&old_position)
        );
    }

    #[test]
    fn editing_pin_validates_roundtrips_and_restores_wires_on_undo() {
        let mut canvas = Canvas::empty();
        let uid = canvas.scene_mut().add_subpackage(0.0, 0.0);
        PinGenerator::new(uid.clone())
            .apply(&mut canvas, false)
            .unwrap();
        let resistor = canvas.scene_mut().add_default_resistor(-80.0, 8.0);
        let pin_id = format!("{uid}-pin1");
        let resistor_pin = format!("{resistor}-rPin");
        let from = canvas.scene().pin_scene(&pin_id).unwrap();
        let to = canvas.scene().pin_scene(&resistor_pin).unwrap();
        canvas
            .scene_mut()
            .connect_pins(&pin_id, from, &resistor_pin, to);
        canvas.mark_saved();
        let mut editor = PinEditor::new(&canvas, uid.clone(), "pin1").unwrap();
        assert!(!editor.apply(&mut canvas, false, false).unwrap());
        editor.pin.id = "pin2".into();
        assert!(editor.apply(&mut canvas, false, false).is_err());
        editor.pin.id = "new-pin".into();
        editor.pin.label = "bad;label".into();
        assert!(editor.apply(&mut canvas, false, false).is_err());
        assert!(editor.apply(&mut canvas, true, false).is_err());
        assert_eq!(canvas.scene().wires().len(), 1);
        editor.pin.label = "Reset input".into();
        editor.pin.pin_type = "rst".into();
        editor.pin.xpos = -16;
        editor.pin.space = 3;
        assert!(editor.apply(&mut canvas, false, false).unwrap());
        assert!(canvas.scene().wires().is_empty());
        let saved = canvas.to_circ1();
        let mut restored = Canvas::empty();
        restored.load_circ1(&saved, None).unwrap();
        assert_eq!(
            restored.get_package_pin(&uid, "new-pin"),
            Some(editor.pin.clone())
        );
        canvas.undo();
        assert_eq!(canvas.scene().wires().len(), 1);
        assert_eq!(
            canvas.get_package_pin(&uid, "pin1"),
            Some(editor.original.clone())
        );
        canvas.redo();
        assert!(canvas.scene().wires().is_empty());
        assert!(editor.apply(&mut canvas, false, false).is_err());
    }

    #[test]
    fn deleting_pin_is_guarded_and_undoable() {
        let mut canvas = Canvas::empty();
        let uid = canvas.scene_mut().add_subpackage(0.0, 0.0);
        PinGenerator::new(uid.clone())
            .apply(&mut canvas, false)
            .unwrap();
        let resistor = canvas.scene_mut().add_default_resistor(-80.0, 8.0);
        let from_id = format!("{uid}-pin1");
        let to_id = format!("{resistor}-rPin");
        let from = canvas.scene().pin_scene(&from_id).unwrap();
        let to = canvas.scene().pin_scene(&to_id).unwrap();
        canvas.scene_mut().connect_pins(&from_id, from, &to_id, to);
        let editor = PinEditor::new(&canvas, uid.clone(), "pin1").unwrap();
        assert!(editor.apply(&mut canvas, true, true).is_err());
        assert!(editor.apply(&mut canvas, false, true).unwrap());
        assert!(canvas.get_package_pin(&uid, "pin1").is_none());
        assert!(canvas.scene().wires().is_empty());
        canvas.undo();
        assert_eq!(canvas.scene().wires().len(), 1);
        assert_eq!(
            canvas.get_package_pin(&uid, "pin1"),
            Some(editor.original.clone())
        );
        canvas.redo();
        assert!(canvas.get_package_pin(&uid, "pin1").is_none());
        assert!(editor.apply(&mut canvas, false, true).is_err());
    }

    #[test]
    fn moving_pin_keeps_connected_wire_attached() {
        let mut canvas = Canvas::empty();
        let uid = canvas.scene_mut().add_subpackage(0.0, 0.0);
        PinGenerator::new(uid.clone())
            .apply(&mut canvas, false)
            .unwrap();
        let resistor = canvas.scene_mut().add_default_resistor(-80.0, 8.0);
        let from_id = format!("{uid}-pin1");
        let to_id = format!("{resistor}-rPin");
        let from = canvas.scene().pin_scene(&from_id).unwrap();
        let to = canvas.scene().pin_scene(&to_id).unwrap();
        canvas.scene_mut().connect_pins(&from_id, from, &to_id, to);
        let mut editor = PinEditor::new(&canvas, uid.clone(), "pin1").unwrap();
        editor.pin.xpos = -24;
        editor.apply(&mut canvas, false, false).unwrap();
        let new_position = canvas.scene().pin_scene(&from_id).unwrap();
        assert_eq!(
            canvas.scene().wires()[0].points.first(),
            Some(&new_position)
        );
        canvas.undo();
        assert_eq!(canvas.scene().wires()[0].points.first(), Some(&from));
    }

    #[test]
    fn generation_is_validated_undoable_and_saved() {
        let mut canvas = Canvas::empty();
        let uid = canvas.scene_mut().add_subpackage(0.0, 0.0);
        let mut generator = PinGenerator::new(uid.clone());
        canvas.mark_saved();
        assert!(generator.apply(&mut canvas, true).is_err());
        assert!(!canvas.is_modified());
        assert!(generator.apply(&mut canvas, false).unwrap());
        assert_eq!(canvas.scene().package_ref(&uid).unwrap().pins.len(), 8);
        let saved = canvas.to_circ1();
        let mut reloaded = Canvas::empty();
        reloaded.load_circ1(&saved, None).unwrap();
        assert_eq!(
            canvas.scene().package_ref(&uid).unwrap().pins,
            reloaded.scene().package_ref(&uid).unwrap().pins
        );
        canvas.undo();
        assert!(canvas.scene().package_ref(&uid).unwrap().pins.is_empty());
        canvas.redo();
        assert_eq!(canvas.to_circ1(), saved);
        generator.clear = false;
        assert!(generator.apply(&mut canvas, false).is_err());
        assert_eq!(canvas.to_circ1(), saved);
        generator.start = 9;
        assert!(generator.apply(&mut canvas, false).is_err());
        generator.left = 0;
        generator.right = 0;
        generator.top = 4;
        assert!(generator.apply(&mut canvas, false).is_err());
        generator.top = 1;
        assert!(generator.apply(&mut canvas, false).unwrap());
        assert_eq!(canvas.scene().package_ref(&uid).unwrap().pins.len(), 9);
    }

    #[test]
    fn generation_rejects_bad_names_missing_targets_and_unrepresentable_dimensions() {
        let mut canvas = Canvas::empty();
        let uid = canvas.scene_mut().add_subpackage(0.0, 0.0);
        let mut generator = PinGenerator::new(uid);
        generator.prefix = "bad;name".into();
        assert!(generator.apply(&mut canvas, false).is_err());
        generator.prefix = "pin".into();
        generator.left = MAX_SIDE_PINS + 1;
        assert!(generator.apply(&mut canvas, false).is_err());
        generator.left = 1;
        generator.uid = "missing".into();
        assert!(generator.apply(&mut canvas, false).is_err());
        assert!(!canvas.can_undo());
    }

    #[test]
    fn replacing_pins_and_undo_restores_removed_connections() {
        let mut canvas = Canvas::empty();
        let uid = canvas.scene_mut().add_subpackage(0.0, 0.0);
        let resistor = canvas.scene_mut().add_default_resistor(-80.0, 8.0);
        let mut generator = PinGenerator::new(uid.clone());
        generator.apply(&mut canvas, false).unwrap();
        let package_pin = format!("{uid}-pin1");
        let resistor_pin = format!("{resistor}-rPin");
        let first = canvas.scene().pin_scene(&package_pin).unwrap();
        let second = canvas.scene().pin_scene(&resistor_pin).unwrap();
        canvas
            .scene_mut()
            .connect_pins(&package_pin, first, &resistor_pin, second);
        assert_eq!(canvas.scene().wires().len(), 1);
        generator.prefix = "new".into();
        generator.apply(&mut canvas, false).unwrap();
        assert!(canvas.scene().wires().is_empty());
        canvas.undo();
        assert_eq!(canvas.scene().wires().len(), 1);
        assert!(canvas.scene().pin_scene(&package_pin).is_some());
        canvas.redo();
        assert!(canvas.scene().wires().is_empty());
    }
}
