//! CIRC1 file format import/export, clipboard serialization, circuit lowering, and ID allocation.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::slice;

use super::Scene;
use super::item::Item;
use super::wires::pin_belongs;
use crate::Circuit;
use crate::canvas::geom::Point;
use crate::canvas::wire::Wire;
use crate::circ1;
use crate::components::*;
use crate::subcircuit;

fn remap_pin(pin: &str, map: &HashMap<String, String>) -> Option<String> {
    map.iter()
        .filter(|(old, _)| pin_belongs(pin, slice::from_ref(old)))
        .max_by_key(|(old, _)| old.len())
        .map(|(old, new)| format!("{}{}", new, &pin[old.len()..]))
}

fn hidden_mcu_circ1(id: &str, m: &crate::mcu::McuComp) -> String {
    let mut attrs = String::new();
    if m.device.freq > 0.0 {
        attrs.push_str(&format!(
            " Frequency=\"{}\"",
            crate::units::format_si(m.device.freq, "Hz")
        ));
    }
    attrs.push_str(&format!(
        " ForceFreq=\"{}\"",
        if m.force_freq { "true" } else { "false" }
    ));
    if let Some(p) = &m.firmware {
        attrs.push_str(&format!(" Program=\"{p}\""));
    }
    attrs.push_str(&format!(
        " Auto_Load=\"{}\"",
        if m.auto_load { "true" } else { "false" }
    ));
    attrs.push_str(&format!(
        " savePGM=\"{}\"",
        if m.save_pgm { "true" } else { "false" }
    ));
    if m.save_pgm {
        let pgm: String = m
            .device
            .flash_words()
            .iter()
            .map(|w| format!("{w},"))
            .collect();
        attrs.push_str(&format!(" pgm=\"{pgm}\""));
    }
    format!("<item itemtype=\"MCU\" CircId=\"{id}\"{attrs} />\n")
}

impl Scene {
    pub fn selection_to_circ1(&self) -> Option<String> {
        self.selection_to_circ1_with_origin(None)
    }

    pub(crate) fn selection_to_circ1_with_origin(&self, origin: Option<&str>) -> Option<String> {
        if !self.any_selected() {
            return None;
        }
        let mut s = Scene::new();
        s.settings = self.settings.clone();
        let selected: Vec<String> = self
            .items
            .iter()
            .filter(|it| it.selected)
            .map(|it| it.id.clone())
            .collect();
        for it in &self.items {
            if it.selected {
                let mut item = it.clone();
                if item.source_dir.is_none() {
                    item.source_dir = origin.map(str::to_owned);
                }
                item.links.retain(|id| selected.contains(id));
                s.items.push(item);
            }
        }
        for item in &s.items {
            for pin in item.pins() {
                if self.inverted_pins.contains(&pin.id) {
                    s.inverted_pins.insert(pin.id);
                }
            }
        }
        for w in &self.wires {
            if w.selected
                && pin_belongs(&w.start_pin, &selected)
                && w.end_pin
                    .as_deref()
                    .is_some_and(|pin| pin_belongs(pin, &selected))
            {
                s.wires.push(w.clone());
            }
        }
        if s.items.is_empty() {
            return None;
        }
        Some(s.to_circ1())
    }

    pub fn paste_circ1(&mut self, src: &str, delta: Point) -> crate::Result<bool> {
        self.paste_circ1_with(src, delta, &crate::subcircuit::SubcSearch::default())
    }

    pub fn paste_circ1_with(
        &mut self,
        src: &str,
        delta: Point,
        search: &crate::subcircuit::SubcSearch,
    ) -> crate::Result<bool> {
        let incoming = Scene::from_circ1_with(src, search)?;
        Ok(self.paste_scene(incoming, delta))
    }

    pub(crate) fn paste_scene(&mut self, incoming: Scene, delta: Point) -> bool {
        if incoming.items.is_empty() && incoming.wires.is_empty() {
            return false;
        }
        self.clear_selection();
        let mut id_map = HashMap::new();
        let mut pasted_items = Vec::with_capacity(incoming.items.len());
        for mut it in incoming.items {
            let old = it.id.clone();
            let new_id = match &mut it.kind {
                Part::Mcu(mcu) => {
                    let device = if !mcu.device.is_empty() {
                        mcu.device.clone()
                    } else {
                        subcircuit::device_from_id(&old)
                    };
                    let id = self.alloc_unique_id(&device);
                    mcu.mcu.rebind_id(&id);
                    id
                }
                Part::QemuDevice(qemu) => {
                    let device = if !qemu.qemu.device.is_empty() {
                        qemu.qemu.device.clone()
                    } else {
                        subcircuit::device_from_id(&old)
                    };
                    let id = self.alloc_unique_id(&device);
                    qemu.qemu.rebind_id(&id);
                    id
                }
                Part::SubPackage(sp) => {
                    let id = self.alloc_unique_id("SubPackage");
                    if sp.package.name == old {
                        sp.package.name = id.clone();
                    }
                    id
                }
                k => self.alloc_id(k),
            };
            id_map.insert(old.clone(), new_id.clone());
            it.id = new_id;
            it.x += delta.x;
            it.y += delta.y;
            it.selected = true;
            if it.label.is_empty() || it.label == old {
                it.label = it.id.clone();
            }
            pasted_items.push(it);
        }
        for mut it in pasted_items {
            if !it.links.is_empty() {
                it.links = it
                    .links
                    .iter()
                    .filter_map(|target| id_map.get(target).cloned())
                    .collect();
            }
            self.add_saved_item(it);
        }
        for pin in &incoming.inverted_pins {
            if let Some(mapped) = remap_pin(pin, &id_map) {
                self.inverted_pins.insert(mapped);
            }
        }
        let mut wire_map = HashMap::new();
        for mut w in incoming.wires {
            if !w.closed() {
                continue;
            }
            let Some(start) = remap_pin(&w.start_pin, &id_map) else {
                continue;
            };
            let Some(end_old) = w.end_pin.clone() else {
                continue;
            };
            let Some(end) = remap_pin(&end_old, &id_map) else {
                continue;
            };
            let old_id = w.id.clone();
            w.id = self.alloc_wire_id();
            wire_map.insert(old_id, w.id.clone());
            w.start_pin = start;
            w.end_pin = Some(end);
            w.translate(delta.x, delta.y);
            w.selected = true;
            self.wires.push(w);
        }
        for mut scope in incoming.wire_scopes {
            scope.wire_ids = scope
                .wire_ids
                .iter()
                .filter_map(|id| wire_map.get(id).cloned())
                .collect();
            if scope.wire_ids.is_empty() {
                continue;
            }
            let base = scope.id.clone();
            let mut n = 2;
            while self
                .wire_scopes
                .iter()
                .any(|existing| existing.id == scope.id)
            {
                scope.id = format!("{base}-{n}");
                n += 1;
            }
            self.wire_scopes.push(scope);
        }
        true
    }

    fn alloc_id(&mut self, part: &Part) -> String {
        let prefix = part.id_prefix().to_string();
        self.alloc_unique_id(&prefix)
    }

    pub fn analog_dt(&self) -> f64 {
        self.settings.analog_dt()
    }

    pub fn to_circuit(&self) -> Circuit {
        let mut c = Circuit::new();
        c.dt = self.settings.analog_dt();
        c.max_nl_steps = self.settings.nl_steps;
        c.ps_per_sec = self.settings.ps_per_sec();
        for it in &self.items {
            if let (Part::SdCard(sd), Some(dir)) = (&it.kind, &it.source_dir) {
                let mut sd = sd.clone();
                if !sd.file.is_empty() {
                    sd.file = Path::new(dir).join(&sd.file).to_string_lossy().into_owned();
                }
                Part::SdCard(sd).add_to_circuit(&it.id, &mut c);
            } else {
                it.kind.add_to_circuit(&it.id, &mut c);
            }
            if !it.links.is_empty() {
                c.set_links(&it.id, it.links.clone());
            }
        }
        for h in &self.hidden {
            c.add_comp(h.clone());
        }
        for w in &self.wires {
            if let Some(end) = &w.end_pin {
                c.connect(&w.start_pin, end);
            }
        }
        for pin_id in &self.inverted_pins {
            c.set_pin_inverted(pin_id, self.is_pin_inverted(pin_id));
        }
        c
    }

    pub fn from_circ1(src: &str) -> crate::Result<Self> {
        Self::from_circ1_with(src, &crate::subcircuit::SubcSearch::default())
    }

    pub fn from_circ1_with(
        src: &str,
        search: &crate::subcircuit::SubcSearch,
    ) -> crate::Result<Self> {
        Self::from_circ1_with_origin(src, search, None)
    }

    pub(crate) fn from_circ1_with_origin(
        src: &str,
        search: &crate::subcircuit::SubcSearch,
        origin: Option<&str>,
    ) -> crate::Result<Self> {
        let parsed = circ1::load_circ1(src)?;
        let mut s = Scene::new();
        s.settings = parsed.circ.clone();
        let missing_positions: HashSet<String> = parsed
            .items
            .iter()
            .filter(|item| item.graphic.pos.is_none())
            .map(|item| item.circ_id.clone())
            .collect();

        for it in parsed.items {
            let source_dir = it.graphic.source_dir.as_deref().or(origin);
            let item_search = search.with_source_dir(source_dir);
            let search = &item_search;
            let (x, y) = it.graphic.pos.unwrap_or((0.0, 0.0));
            let mut item = Item::new(it.circ_id.clone(), x, y, it.part);
            item.source_dir = source_dir.map(str::to_owned);
            item.rotation = it.graphic.rotation;
            item.hflip = it.graphic.hflip;
            item.vflip = it.graphic.vflip;
            item.label = it.graphic.label.unwrap_or_else(|| it.circ_id.clone());
            item.show_id = it.graphic.show_id;
            if let Some((lx, ly)) = it.graphic.label_pos {
                item.label_x = lx;
                item.label_y = ly;
                item.custom_label_pos = true;
            }
            item.label_rot = it.graphic.label_rot;
            item.show_val = it.graphic.show_val;
            item.show_prop = it.graphic.show_prop.unwrap_or_default();
            if let Some((vx, vy)) = it.graphic.val_pos {
                item.val_x = vx;
                item.val_y = vy;
                item.custom_val_pos = true;
            }
            item.val_rot = it.graphic.val_rot;
            item.main_comp =
                it.graphic.main_comp || matches!(&item.kind, Part::Mcu(mcu) if mcu.is_main_comp);
            if let Part::Mcu(ref mut mcu) = item.kind {
                mcu.is_main_comp = item.main_comp;
            }
            item.links = it.graphic.links;
            item.board = it.graphic.board;

            // Handle Mcu, QemuDevice, Subcircuit view loading
            match &mut item.kind {
                Part::Mcu(mcu) => {
                    let dev = if !mcu.device.is_empty() && mcu.device != item.id {
                        crate::subcircuit::device_from_id(&mcu.device)
                    } else {
                        crate::subcircuit::device_from_id(&item.id)
                    };
                    let spec = crate::mcu::McuItemSpec {
                        device: dev.clone(),
                        frequency: if mcu.mcu.device.freq > 0.0 {
                            Some(mcu.mcu.device.freq)
                        } else {
                            None
                        },
                        force_freq: mcu.mcu.force_freq,
                        program: mcu.mcu.firmware.clone(),
                        auto_load: mcu.mcu.auto_load,
                        save_pgm: mcu.mcu.save_pgm,
                        pgm: if mcu.pgm.is_empty() {
                            None
                        } else {
                            Some(mcu.pgm.clone())
                        },
                        logic_symbol: mcu.logic_symbol,
                        package_name: if mcu.package.name.is_empty() {
                            None
                        } else {
                            Some(mcu.package.name.clone())
                        },
                        rst_enabled: mcu.rst_enabled,
                        ext_osc: mcu.ext_osc,
                        wdt_enabled: mcu.wdt_enabled,
                        clk_out: mcu.clk_out,
                    };
                    if let Ok(view) = crate::mcu::instantiate_view(&item.id, &spec, search) {
                        mcu.device = dev;
                        mcu.mcu = view.mcu;
                        mcu.packages = view.packages;
                        mcu.package = view.package;
                        mcu.logic_symbol = view.logic_symbol;
                    } else {
                        let packages = crate::mcu::load_packages(&dev, search);
                        let pkg = crate::mcu::canvas_package(
                            &mcu.mcu,
                            &item.id,
                            &packages,
                            mcu.logic_symbol,
                            spec.package_name.as_deref(),
                        );
                        mcu.device = dev;
                        mcu.packages = packages;
                        mcu.package = pkg;
                    }
                    if let Some((_, image)) = it
                        .attrs
                        .iter()
                        .find(|(name, _)| name.eq_ignore_ascii_case("eeprom"))
                    {
                        mcu.set_prop_text("Eeprom", image)
                            .map_err(|error| crate::Error::Parse(error.to_string()))?;
                    }
                }
                Part::QemuDevice(qemu) => {
                    let mut view =
                        crate::qemu::instantiate_qemu_view(&item.id, &qemu.qemu.device, search);
                    view.qemu.firmware_dir = search.circuit_dir.clone();
                    if !qemu.qemu.firmware.is_empty() {
                        view.qemu.firmware = qemu.qemu.firmware.clone();
                    }
                    if !qemu.qemu.extra_args.is_empty() {
                        view.qemu.extra_args = qemu.qemu.extra_args.clone();
                    }
                    qemu.package = view.package;
                    qemu.packages = view.packages;
                    qemu.qemu = view.qemu;
                }
                Part::Subcircuit(subc) => {
                    subc.firmware_dir = search.circuit_dir.clone();
                    if let Ok(view) = subcircuit::load_view(
                        &item.id,
                        &subc.device,
                        search,
                        subc.logic_symbol,
                        Some(&subc.package.name),
                    ) {
                        subc.package = view.package;
                        subc.packages = view.packages;
                        subc.nested_path = view.nested_path;
                        subc.logic_symbol = view.logic_symbol;
                        if !subc.program.is_empty() {
                            subc.nested_src = subcircuit::set_nested_mcu_program(
                                &view.nested_src,
                                None,
                                &subc.program,
                            );
                        } else {
                            subc.nested_src = view.nested_src;
                            if let Some(prog) = subcircuit::nested_mcu_program(&subc.nested_src) {
                                subc.program = prog;
                            }
                        }
                    } else if !subc.program.is_empty() && !subc.nested_src.is_empty() {
                        subc.nested_src = subcircuit::set_nested_mcu_program(
                            &subc.nested_src,
                            None,
                            &subc.program,
                        );
                    }
                    if !subc.exposed_overrides.is_empty() && !subc.nested_src.is_empty() {
                        subc.nested_src = subcircuit::apply_exposed_overrides(
                            &subc.nested_src,
                            &subc.exposed_overrides,
                        );
                        subc.sync_program_from_exposed_override();
                    }
                    if let Some(dir) = item.source_dir.as_deref() {
                        subc.resolve_background_from_origin(Path::new(dir));
                    } else {
                        subc.resolve_background(search.circuit_dir.as_deref());
                    }
                    subc.refresh_board_children();
                }
                Part::SubPackage(sp) => {
                    if let Some(dir) = item.source_dir.as_deref() {
                        sp.resolve_background_from_origin(Path::new(dir));
                    } else {
                        sp.resolve_background(search.circuit_dir.as_deref());
                    }
                }
                Part::Shape(shape)
                    if item.source_dir.is_some()
                        && !shape.image_file.is_empty()
                        && (!shape.embed_bck || shape.bck_data.is_empty()) =>
                {
                    shape.image_pixmap = None;
                    if let Some(dir) = &search.circuit_dir {
                        let path = dir.join(&shape.image_file);
                        shape.load_image_from_path(&path, false);
                    }
                }
                Part::WaveGen(wg) => {
                    if item.source_dir.is_some() && !wg.file.is_empty() {
                        let path = search.circuit_dir.as_ref().map(|dir| dir.join(&wg.file));
                        wg.wav_data = path
                            .and_then(|path| crate::wav::WavData::from_file(path).ok())
                            .map(|wav| wav.samples);
                    }
                    if item.source_dir.is_none() && wg.wav_data.is_none() && !wg.file.is_empty() {
                        let candidate = search.circuit_dir.as_ref().map(|d| d.join(&wg.file));
                        let resolved = candidate.filter(|p| p.exists());
                        let wav_res = if let Some(p) = resolved {
                            crate::wav::WavData::from_file(p)
                        } else {
                            crate::wav::WavData::from_file(&wg.file)
                        };
                        if let Ok(wav) = wav_res {
                            wg.wav_data = Some(wav.samples);
                        }
                    }
                }
                _ => {}
            }

            let item_id = item.id.clone();
            let pins = item.pins();
            s.add_saved_item(item);
            if let Some(inverted) = &it.graphic.invert_pins {
                let prefix = format!("{item_id}-");
                for pin in pins {
                    if let Some(local) = pin.id.strip_prefix(&prefix) {
                        let listed = inverted.iter().any(|id| id == local);
                        let override_pin = if it.graphic.invert_pins_absolute {
                            s.default_sim_pin_inversion(&pin.id)
                                .is_some_and(|default| default != listed)
                        } else {
                            listed
                        };
                        if override_pin {
                            s.inverted_pins.insert(pin.id);
                        }
                    }
                }
            }
        }

        // Infer missing Pos from connector endpoints if any
        let mut pin_pos = std::collections::HashMap::new();
        for c in &parsed.connectors {
            if let Some(first) = c.points.first() {
                pin_pos.insert(c.start.clone(), Point::new(first.0, first.1));
            }
            if let Some(last) = c.points.last() {
                pin_pos.insert(c.end.clone(), Point::new(last.0, last.1));
            }
        }
        for it in &mut s.items {
            if !missing_positions.contains(&it.id) {
                continue;
            }
            for p in it.pins() {
                if let Some(scene) = pin_pos.get(&p.id) {
                    let local = it.map_local(p.local);
                    it.x += scene.x - local.x;
                    it.y += scene.y - local.y;
                    break;
                }
            }
        }

        for (idx, c) in parsed.connectors.into_iter().enumerate() {
            let points: Vec<Point> = c.points.iter().map(|(x, y)| Point::new(*x, *y)).collect();
            let mut wire = Wire::from_saved(
                if c.id.is_empty() {
                    format!("Connector-{}", idx + 1)
                } else {
                    c.id
                },
                c.start,
                c.end,
                points,
            );
            wire.show_meter = c.show_meter;
            s.add_saved_wire(wire);
        }

        for mut ws in parsed.wire_scopes {
            ws.wire_ids
                .retain(|wid| s.wires.iter().any(|w| w.id == *wid && w.closed()));
            if !ws.wire_ids.is_empty() {
                s.wire_scopes.push(ws);
            }
        }

        Ok(s)
    }

    pub fn to_circ1(&self) -> String {
        let mut item_lines = Vec::with_capacity(self.items.len());
        for it in &self.items {
            let mut graphic = it.graphic_attrs();
            let prefix = format!("{}-", it.id);
            let pins = it.pins();
            if pins.iter().any(|pin| self.inverted_pins.contains(&pin.id)) {
                let mut inverted = pins
                    .into_iter()
                    .filter(|pin| self.is_pin_inverted(&pin.id))
                    .filter_map(|pin| pin.id.strip_prefix(&prefix).map(str::to_owned))
                    .collect::<Vec<_>>();
                inverted.sort();
                graphic.invert_pins = Some(inverted);
            }
            item_lines.push(it.kind.write_item(&it.id, &graphic));
        }
        for h in &self.hidden {
            if let crate::elements::Kind::Mcu(m) = &h.kind {
                item_lines.push(hidden_mcu_circ1(&h.id, m));
            }
        }

        let mut connectors = Vec::with_capacity(self.wires.len());
        for w in &self.wires {
            if let Some(end) = &w.end_pin {
                connectors.push(circ1::ParsedConnector {
                    id: w.id.clone(),
                    start: w.start_pin.clone(),
                    end: end.clone(),
                    points: w.points.iter().map(|p| (p.x, p.y)).collect(),
                    show_meter: w.show_meter,
                });
            }
        }

        circ1::write_circ1_with_scopes(&item_lines, &connectors, &self.wire_scopes, &self.settings)
    }
}
