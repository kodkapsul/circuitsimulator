use std::collections::HashSet;

use cs_engine::canvas::Canvas;
use cs_engine::package;
use eframe::egui;

const MAX_SIDE_PINS: usize = 127;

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
