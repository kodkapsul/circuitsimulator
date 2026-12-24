use std::collections::HashMap;
use std::path::Path;
use std::str;

use cs_engine::canvas::{Canvas, Item, Part, Point, to_grid};
use cs_engine::catalog::{self, Catalog};
use cs_engine::i18n;
use cs_engine::library::{self, Library, TYPE_COMPONENT};
use cs_engine::logging;
use cs_engine::subcircuit;
use eframe::egui;
use resvg::{self, tiny_skia, usvg};

include!(env!("CS_COMPONENT_ICONS"));

pub struct ComponentLibrary {
    library: Library,
    icons: HashMap<String, Result<egui::TextureHandle, String>>,
    icon_error: Option<String>,
    pending: Option<String>,
    dragging: Option<String>,
    drop: Option<(String, egui::Pos2)>,
    consuming_click: bool,
    consuming_secondary: bool,
    rotation: f64,
    preview: Option<(String, Item)>,
    pub error: Option<String>,
}

impl Default for ComponentLibrary {
    fn default() -> Self {
        let mut library = Library::new();
        library.add_catalog_mcus(&catalog::standard());
        Self {
            library,
            icons: HashMap::new(),
            icon_error: None,
            pending: None,
            dragging: None,
            drop: None,
            consuming_click: false,
            consuming_secondary: false,
            rotation: 0.0,
            preview: None,
            error: None,
        }
    }
}

impl ComponentLibrary {
    pub fn sync(&mut self, canvas: &Canvas) {
        let expanded: HashMap<_, _> = self
            .library
            .items()
            .iter()
            .filter(|item| item.item_type != TYPE_COMPONENT)
            .map(|item| (item.caption.clone(), item.expanded))
            .collect();
        let filter = self.library.filter().to_owned();
        let recent = self.library.recent_components().to_vec();
        let mut library = Library::new();
        library.add_catalog_mcus(&canvas.subc_search().catalog);
        library.set_filter(&filter);
        library.set_recent_components(recent);
        let expansions: Vec<_> = library
            .items()
            .iter()
            .filter(|item| item.item_type != TYPE_COMPONENT)
            .filter_map(|item| {
                expanded
                    .get(&item.caption)
                    .map(|expanded| (item.id, *expanded))
            })
            .collect();
        for (id, expanded) in expansions {
            library.set_expanded(id, expanded);
        }
        self.library = library;
        self.cancel();
    }

    pub fn refresh(&mut self, canvas: &mut Canvas) -> Result<(), String> {
        let catalog = circuit_catalog(canvas.file_path(), canvas.project_dir())?;
        let current = canvas.subc_search();
        let mut updated = current.clone();
        updated.catalog = catalog.clone();
        for item in canvas.scene().items() {
            match &item.kind {
                Part::Subcircuit(subc) => {
                    if let Some(path) = &subc.nested_path {
                        let search = updated.with_source_dir(item.source_dir.as_deref());
                        let next = subcircuit::resolve_subc(&subc.device, &search)
                            .and_then(|resolved| resolved.path);
                        if next.as_deref() != Some(Path::new(path)) {
                            return Err(format!(
                                "Cannot refresh: the source of '{}' would change or disappear",
                                item.id
                            ));
                        }
                    }
                }
                Part::Mcu(mcu) => {
                    let old_search = current.with_source_dir(item.source_dir.as_deref());
                    let new_search = updated.with_source_dir(item.source_dir.as_deref());
                    let old = old_search
                        .catalog
                        .get(&mcu.device)
                        .map(|item| item.mcu_paths());
                    let new = new_search
                        .catalog
                        .get(&mcu.device)
                        .map(|item| item.mcu_paths());
                    if old != new {
                        return Err(format!(
                            "Cannot refresh: the resources of '{}' would change or disappear",
                            item.id
                        ));
                    }
                }
                _ => {}
            }
        }
        canvas.set_catalog(catalog);
        self.sync(canvas);
        Ok(())
    }

    fn icon(&mut self, ctx: &egui::Context, name: &str) -> Result<egui::TextureId, String> {
        if let Some(icon) = self.icons.get(name) {
            return icon
                .as_ref()
                .map(egui::TextureHandle::id)
                .map_err(Clone::clone);
        }
        let icon = rasterize_icon(name).map(|image| {
            ctx.load_texture(
                format!("component-icon:{name}"),
                image,
                egui::TextureOptions::LINEAR,
            )
        });
        if let Err(error) = &icon {
            logging::log_default(error);
        }
        let result = icon
            .as_ref()
            .map(egui::TextureHandle::id)
            .map_err(Clone::clone);
        self.icons.insert(name.to_owned(), icon);
        result
    }

    pub fn cancel(&mut self) {
        self.pending = None;
        self.dragging = None;
        self.drop = None;
        self.consuming_click = false;
        self.consuming_secondary = false;
        self.rotation = 0.0;
        self.preview = None;
        self.error = None;
    }
}

pub fn circuit_catalog(path: Option<&str>, project_dir: Option<&Path>) -> Result<Catalog, String> {
    let project = project_dir
        .map(|dir| {
            dir.to_str()
                .ok_or_else(|| format!("Project path is not valid Unicode: {}", dir.display()))
        })
        .transpose()?;
    let mut local = catalog::local_subcircuits(path, project);
    for item in catalog::standard().items() {
        local.insert(item.clone());
    }
    Ok(local)
}

fn rasterize_icon(name: &str) -> Result<egui::ColorImage, String> {
    let bytes = COMPONENT_ICONS
        .iter()
        .find_map(|(icon_name, bytes)| (*icon_name == name).then_some(*bytes))
        .ok_or_else(|| format!("Component icon not found: {name}"))?;
    rasterize_svg(name, bytes, 40)
}

pub(crate) fn rasterize_svg(
    name: &str,
    bytes: &[u8],
    size: u32,
) -> Result<egui::ColorImage, String> {
    let svg = str::from_utf8(bytes)
        .map_err(|error| format!("Invalid icon '{name}': {error}"))?
        .replace("currentColor", "white");
    let tree = usvg::Tree::from_data(svg.as_bytes(), &usvg::Options::default())
        .map_err(|error| format!("Cannot parse icon '{name}': {error}"))?;
    let mut pixmap = tiny_skia::Pixmap::new(size, size)
        .ok_or_else(|| format!("Cannot allocate icon '{name}'"))?;
    let dimension = size as f32;
    let scale = (dimension / tree.size().width()).min(dimension / tree.size().height());
    let x = (dimension - tree.size().width() * scale) * 0.5;
    let y = (dimension - tree.size().height() * scale) * 0.5;
    let transform = tiny_skia::Transform::from_row(scale, 0.0, 0.0, scale, x, y);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    Ok(egui::ColorImage::from_rgba_premultiplied(
        [size as usize, size as usize],
        pixmap.data(),
    ))
}
#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::env;
    use std::fs;
    use std::sync::mpsc;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use super::*;
    use crate::canvas_input::{self, EditorPointer};
    use crate::file_actions;
    use crate::simulation::Worker;
    use crate::tests::text_position;
    use cs_engine::canvas::PlaceKind;
    use cs_engine::canvas::scene::Part;

    #[test]
    fn local_library_refresh_places_and_simulates_catalog_subcircuits() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = env::temp_dir().join(format!(
            "cs-egui-local-library-{}-{unique}",
            std::process::id()
        ));
        let vendor = root.join("vendor");
        fs::create_dir_all(&vendor).unwrap();
        let subc = r#"<circuit version="1.0.0">
<item itemtype="SubPackage" CircId="Package-1" Name="Chip" Width="4" Height="4" Pins="Pin; type=; xpos=-8; ypos=8; angle=180; length=8; space=0; id=in; label=in&#xa;" />
<item itemtype="Resistor" CircId="R-1" Resistance="1 kΩ" mainComp="true" />
</circuit>"#;
        let alpha_path = root.join("Alpha.circ1");
        let beta_path = vendor.join("Beta.circ1");
        let itemlib = root.join("custom.xml");
        let parent = root.join("main.circ1");
        fs::write(&alpha_path, subc).unwrap();
        fs::write(&beta_path, subc).unwrap();
        let itemlib_src = r#"<itemlib><itemset category="Custom chips" type="Subcircuit" folder="vendor"><item name="Beta" /></itemset></itemlib>"#;
        fs::write(&itemlib, itemlib_src).unwrap();
        fs::write(&parent, "<circuit version=\"1.0.0\">\n</circuit>").unwrap();

        let mut canvas = Canvas::empty();
        file_actions::load_circuit(&mut canvas, &parent).unwrap();
        let mut library = ComponentLibrary::default();
        library.sync(&canvas);
        assert!(
            library
                .library
                .items()
                .iter()
                .any(|item| item.caption == "Alpha")
        );
        assert!(
            library
                .library
                .items()
                .iter()
                .any(|item| item.caption == "Beta")
        );
        assert!(canvas.placement_preview("Alpha,Subcircuit").is_some());
        assert!(canvas.placement_preview("Beta,Subcircuit").is_some());
        library.library.set_filter("bet");
        let ctx = egui::Context::default();
        let frame = |library: &mut ComponentLibrary, canvas: &mut Canvas, events| {
            let mut rect = egui::Rect::NOTHING;
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(900.0, 700.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    library.show(ctx, true);
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let (area, response) = ui.allocate_exact_size(
                            ui.available_size(),
                            egui::Sense::click_and_drag(),
                        );
                        rect = area;
                        library.canvas_input(canvas, ui, &response, true);
                    });
                },
            );
            (output, rect)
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
        let (output, area) = frame(&mut library, &mut canvas, vec![]);
        let beta = text_position(&output, "Beta");
        frame(&mut library, &mut canvas, click(beta, true));
        frame(&mut library, &mut canvas, click(beta, false));
        assert_eq!(library.pending.as_deref(), Some("Beta,Subcircuit"));
        frame(&mut library, &mut canvas, click(area.center(), true));
        frame(&mut library, &mut canvas, click(area.center(), false));
        assert_eq!(canvas.scene().items().len(), 1);
        assert!(canvas.undo().history);
        assert!(canvas.redo().history);

        let source = canvas.to_circ1();
        fs::write(&parent, &source).unwrap();
        let mut reloaded = Canvas::empty();
        file_actions::load_circuit(&mut reloaded, &parent).unwrap();
        let item = reloaded
            .scene()
            .items()
            .iter()
            .find(|item| matches!(item.kind, Part::Subcircuit(_)))
            .unwrap();
        let Part::Subcircuit(subcircuit) = &item.kind else {
            unreachable!();
        };
        assert_eq!(subcircuit.nested_path.as_deref(), beta_path.to_str());
        let mut worker = Worker::start_with_search(
            source,
            parent.to_str().unwrap().to_owned(),
            egui::Context::default(),
            None,
            reloaded.subc_search(),
        )
        .unwrap();
        let (sender, receiver) = mpsc::channel();
        worker
            .inspect(move |canvas| {
                let path = canvas
                    .scene()
                    .items()
                    .iter()
                    .find_map(|item| match &item.kind {
                        Part::Subcircuit(subcircuit) => subcircuit.nested_path.clone(),
                        _ => None,
                    });
                sender.send(path).unwrap();
            })
            .unwrap();
        assert_eq!(
            receiver
                .recv_timeout(Duration::from_secs(10))
                .unwrap()
                .as_deref(),
            beta_path.to_str()
        );
        worker.stop().unwrap();
        worker.join().unwrap();

        fs::remove_file(&itemlib).unwrap();
        assert!(library.refresh(&mut reloaded).is_err());
        assert!(reloaded.placement_preview("Beta,Subcircuit").is_some());
        fs::write(&itemlib, itemlib_src).unwrap();
        library.library.set_filter("Alpha");
        fs::remove_file(&alpha_path).unwrap();
        library.refresh(&mut reloaded).unwrap();
        assert_eq!(library.library.filter(), "Alpha");
        assert!(
            !library
                .library
                .items()
                .iter()
                .any(|item| item.caption == "Alpha")
        );
        assert!(
            library
                .library
                .items()
                .iter()
                .any(|item| item.caption == "Beta")
        );
        let other = root.join("other");
        fs::create_dir(&other).unwrap();
        let other_circuit = other.join("other.circ1");
        fs::write(&other_circuit, "<circuit version=\"1.0.0\">\n</circuit>").unwrap();
        file_actions::load_circuit(&mut reloaded, &other_circuit).unwrap();
        library.sync(&reloaded);
        assert!(
            !library
                .library
                .items()
                .iter()
                .any(|item| item.caption == "Beta")
        );
        assert_eq!(library.library.filter(), "Alpha");

        fs::remove_file(beta_path).unwrap();
        fs::remove_file(itemlib).unwrap();
        fs::remove_file(parent).unwrap();
        fs::remove_file(other_circuit).unwrap();
        fs::remove_dir(other).unwrap();
        fs::remove_dir(vendor).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn catalog_icons_are_bundled_small_and_share_the_mcu_symbol() {
        let library = ComponentLibrary::default();
        let mut mcu_count = 0;
        let mut names = HashSet::new();
        for item in library.library.items() {
            if item.item_type != TYPE_COMPONENT {
                continue;
            }
            assert!(!item.icon.is_empty(), "{} has no icon", item.caption);
            if item.comp_type == "MCU" {
                mcu_count += 1;
                assert_eq!(item.icon, "ic2.svg");
            }
            if item.kind == Some(PlaceKind::QemuDevice) {
                assert_eq!(item.icon, "ic2.svg");
            }
            names.insert(item.icon.as_str());
        }
        assert!(mcu_count > 1);
        for name in names {
            let image = rasterize_icon(name).unwrap();
            assert_eq!(image.size, [40, 40]);
            assert!(
                image.pixels.iter().any(|pixel| pixel.a() != 0),
                "{name} has no visible pixels"
            );
        }
        assert_ne!(
            rasterize_icon("resistor.svg").unwrap().pixels,
            rasterize_icon("ic2.svg").unwrap().pixels
        );
        assert!(rasterize_icon("missing.svg").is_err());
    }

    #[test]
    fn palette_select_click_drag_cancel_and_undo() {
        fn icon_rect(shape: &egui::Shape, id: egui::TextureId) -> Option<egui::Rect> {
            match shape {
                egui::Shape::Mesh(mesh) if mesh.texture_id == id => Some(mesh.calc_bounds()),
                egui::Shape::Rect(rect)
                    if rect
                        .brush
                        .as_ref()
                        .is_some_and(|brush| brush.fill_texture_id == id) =>
                {
                    Some(rect.rect)
                }
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| icon_rect(shape, id)),
                _ => None,
            }
        }
        let ctx = egui::Context::default();
        let mut canvas = Canvas::new();
        canvas
            .load_circ1(r#"<circuit version="1.0.0"/>"#, None)
            .unwrap();
        let mut library = ComponentLibrary::default();
        library.library.set_filter("resistor");
        let mut pointer: Option<EditorPointer> = None;
        let mut frame = |library: &mut ComponentLibrary, canvas: &mut Canvas, enabled, events| {
            let mut placed = false;
            let mut rect = egui::Rect::NOTHING;
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(900.0, 700.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    library.show(ctx, enabled);
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let size = ui.available_size();
                        canvas.set_view_size(f64::from(size.x), f64::from(size.y));
                        let (area, response) =
                            ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                        rect = area;
                        let (changed, consumed) =
                            library.canvas_input(canvas, ui, &response, enabled);
                        if enabled {
                            let preview = library.take_preview(canvas, ui, &response);
                            library.restore_preview(preview);
                        }
                        placed = changed;
                        canvas_input::editor_pointer_input(
                            canvas,
                            ui,
                            &response,
                            &mut pointer,
                            enabled && !consumed,
                        );
                    });
                },
            );
            (output, rect, placed)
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
        let (output, area, _) = frame(&mut library, &mut canvas, true, vec![]);
        let icon = library.icons["resistor.svg"].as_ref().unwrap().id();
        let rect = output
            .shapes
            .iter()
            .find_map(|shape| icon_rect(&shape.shape, icon))
            .expect("resistor icon was not painted");
        assert!(rect.width() <= 20.0 && rect.height() <= 20.0);
        frame(&mut library, &mut canvas, true, click(rect.center(), true));
        frame(&mut library, &mut canvas, true, click(rect.center(), false));
        assert_eq!(library.pending.as_deref(), Some("Resistor"));
        let pos = area.center();
        frame(
            &mut library,
            &mut canvas,
            true,
            vec![egui::Event::PointerMoved(pos)],
        );
        assert!(library.preview.is_some());
        let expected = to_grid(canvas.viewport().map_to_circuit(Point::new(
            f64::from(pos.x - area.min.x),
            f64::from(pos.y - area.min.y),
        )));
        assert_eq!(library.preview.as_ref().unwrap().1.position(), expected);
        frame(
            &mut library,
            &mut canvas,
            true,
            vec![egui::Event::Key {
                key: egui::Key::R,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert_eq!(library.rotation, 90.0);
        assert_eq!(library.preview.as_ref().unwrap().1.rotation, 90.0);
        let (_, _, placed) = frame(&mut library, &mut canvas, true, click(pos, true));
        assert!(
            placed,
            "pending={:?} error={:?} area={:?} pos={:?}",
            library.pending, library.error, area, pos
        );
        frame(&mut library, &mut canvas, true, click(pos, false));
        assert_eq!(canvas.scene().items().len(), 1);
        assert_eq!(canvas.scene().items()[0].rotation, 90.0);
        assert!(!canvas.scene().drawing());
        assert!(matches!(canvas.scene().items()[0].kind, Part::Resistor(_)));
        assert_eq!(library.pending.as_deref(), Some("Resistor"));
        let next = pos + egui::vec2(40.0, 0.0);
        let (_, _, placed) = frame(&mut library, &mut canvas, true, click(next, true));
        frame(&mut library, &mut canvas, true, click(next, false));
        assert!(placed);
        assert_eq!(canvas.scene().items().len(), 2);
        assert_eq!(canvas.scene().items()[1].rotation, 90.0);
        assert!(canvas.can_undo());
        canvas.undo();
        assert_eq!(canvas.scene().items().len(), 1);
        canvas.redo();
        assert_eq!(canvas.scene().items().len(), 2);
        canvas.undo();
        let secondary = |pressed| {
            vec![egui::Event::PointerButton {
                pos: next,
                button: egui::PointerButton::Secondary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }]
        };
        frame(&mut library, &mut canvas, true, secondary(true));
        frame(&mut library, &mut canvas, true, secondary(false));
        assert!(library.pending.is_none());

        let (output, _, _) = frame(&mut library, &mut canvas, true, vec![]);
        let resistor = text_position(&output, "Resistor");
        frame(&mut library, &mut canvas, true, click(resistor, true));
        let drop_pos = pos + egui::vec2(80.0, 40.0);
        frame(
            &mut library,
            &mut canvas,
            true,
            vec![egui::Event::PointerMoved(drop_pos)],
        );
        assert!(library.dragging.is_some());
        assert_eq!(library.preview.as_ref().unwrap().1.rotation, 0.0);
        frame(
            &mut library,
            &mut canvas,
            true,
            vec![egui::Event::Key {
                key: egui::Key::R,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert_eq!(library.preview.as_ref().unwrap().1.rotation, 0.0);
        let (_, _, placed) = frame(&mut library, &mut canvas, true, click(drop_pos, false));
        assert!(placed);
        assert_eq!(canvas.scene().items().len(), 2);
        assert_ne!(canvas.scene().items()[0].x, canvas.scene().items()[1].x);
        canvas.undo();
        assert_eq!(canvas.scene().items().len(), 1);

        let (output, _, _) = frame(&mut library, &mut canvas, true, vec![]);
        let resistor = text_position(&output, "Resistor");
        frame(&mut library, &mut canvas, true, click(resistor, true));
        frame(&mut library, &mut canvas, true, click(resistor, false));
        frame(&mut library, &mut canvas, false, click(pos, true));
        frame(&mut library, &mut canvas, false, click(pos, false));
        assert!(library.pending.is_none());
        assert_eq!(canvas.scene().items().len(), 1);
        let (output, _, _) = frame(&mut library, &mut canvas, true, vec![]);
        let resistor = text_position(&output, "Resistor");
        frame(&mut library, &mut canvas, true, click(resistor, true));
        let outside = egui::pos2(920.0, 710.0);
        frame(
            &mut library,
            &mut canvas,
            true,
            vec![egui::Event::PointerMoved(outside)],
        );
        let (_, _, placed) = frame(&mut library, &mut canvas, true, click(outside, false));
        assert!(!placed);
        assert_eq!(canvas.scene().items().len(), 1);
        library.pending = Some("unrecognized-component".into());
        frame(
            &mut library,
            &mut canvas,
            true,
            vec![egui::Event::PointerMoved(pos)],
        );
        let (_, _, placed) = frame(&mut library, &mut canvas, true, click(pos, true));
        frame(&mut library, &mut canvas, true, click(pos, false));
        assert!(!placed);
        assert!(
            library
                .error
                .as_deref()
                .is_some_and(|error| error.contains("unrecognized-component"))
        );
        assert_eq!(canvas.scene().items().len(), 1);

        let (output, _, _) = frame(&mut library, &mut canvas, true, vec![]);
        let resistor = text_position(&output, "Resistor");
        frame(&mut library, &mut canvas, true, click(resistor, true));
        frame(&mut library, &mut canvas, true, click(resistor, false));
        frame(
            &mut library,
            &mut canvas,
            true,
            vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert!(library.pending.is_none());
        assert_eq!(canvas.scene().items().len(), 1);
    }
}

impl ComponentLibrary {
    pub fn show(&mut self, ctx: &egui::Context, enabled: bool) -> bool {
        let mut refresh = false;
        if !enabled {
            self.cancel();
        }
        if ctx.input(|input| {
            input.key_pressed(egui::Key::Escape)
                || input
                    .events
                    .iter()
                    .any(|event| matches!(event, egui::Event::WindowFocused(false)))
        }) {
            self.cancel();
        }
        egui::SidePanel::left("component_library")
            .resizable(true)
            .default_width(200.0)
            .width_range(140.0..=420.0)
            .show(ctx, |ui| {
                ui.heading("Components");
                if ui
                    .add_enabled(enabled, egui::Button::new("Refresh local components"))
                    .clicked()
                {
                    refresh = true;
                }
                ui.small("Drag to canvas, or select and click to place.");
                let mut filter = self.library.filter().to_owned();
                if ui
                    .add(egui::TextEdit::singleline(&mut filter).hint_text("Search"))
                    .changed()
                {
                    self.library.set_filter(&filter);
                }
                if let Some(spec) = &self.pending {
                    ui.label(format!("Place: {spec} (R to rotate, Esc to cancel)"));
                }
                if let Some(error) = &self.error {
                    ui.label(format!("Error: {error}"));
                }
                if let Some(error) = &self.icon_error {
                    ui.label(format!("Error: {error}"));
                }
                if !enabled {
                    ui.small("Open a circuit and stop simulation to add components.");
                }
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for row in self.library.visible_rows() {
                        ui.horizontal(|ui| {
                            ui.add_space(row.depth.max(0) as f32 * 12.0);
                            if row.item_type == TYPE_COMPONENT {
                                let spec =
                                    library::canonical_component_spec(&row.caption, &row.comp_type);
                                let button = match self.icon(ctx, &row.icon) {
                                    Ok(texture) => {
                                        let image =
                                            egui::Image::new((texture, egui::vec2(20.0, 20.0)));
                                        egui::Button::image_and_text(image, i18n::tr(&row.caption))
                                            .image_tint_follows_text_color(true)
                                    }
                                    Err(error) => {
                                        if self.icon_error.is_none() {
                                            self.icon_error = Some(error);
                                            ctx.request_repaint();
                                        }
                                        egui::Button::new(i18n::tr(&row.caption))
                                    }
                                };
                                let response = ui
                                    .add_enabled(
                                        enabled,
                                        button
                                            .selected(
                                                self.pending.as_deref() == Some(spec.as_str()),
                                            )
                                            .sense(egui::Sense::click_and_drag()),
                                    )
                                    .on_hover_cursor(egui::CursorIcon::Grab);
                                if response.drag_started() {
                                    self.pending = None;
                                    self.dragging = Some(spec.clone());
                                    self.rotation = 0.0;
                                    self.preview = None;
                                    self.error = None;
                                }
                                if response.clicked() {
                                    self.pending = Some(spec);
                                    self.rotation = 0.0;
                                    self.preview = None;
                                    self.error = None;
                                }
                            } else {
                                let prefix = if row.expanded { "v" } else { ">" };
                                if ui
                                    .button(format!("{prefix} {}", i18n::tr(&row.caption)))
                                    .clicked()
                                {
                                    self.library.set_expanded(row.id, !row.expanded);
                                }
                            }
                        });
                        if self.dragging.is_some() {
                            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                        }
                    }
                });
            });
        if self.dragging.is_some() && ctx.input(|input| input.pointer.primary_released()) {
            let pos = ctx.input(|input| input.pointer.interact_pos());
            if let (Some(spec), Some(pos)) = (self.dragging.take(), pos) {
                self.drop = Some((spec, pos));
            }
        }
        refresh
    }

    pub fn canvas_input(
        &mut self,
        canvas: &mut Canvas,
        ui: &egui::Ui,
        response: &egui::Response,
        enabled: bool,
    ) -> (bool, bool) {
        if !enabled {
            self.cancel();
            return (false, false);
        }
        let was_consuming = self.consuming_click;
        let was_consuming_secondary = self.consuming_secondary;
        let canvas_focused = response.has_focus();
        if self.pending.is_some()
            && (!ui.ctx().wants_keyboard_input() || canvas_focused)
            && ui.input(|input| {
                input.events.iter().any(|event| {
                    matches!(event,
                    egui::Event::Key {
                        key: egui::Key::R,
                        pressed: true,
                        repeat: false,
                        modifiers,
                        ..
                    } if *modifiers == egui::Modifiers::NONE)
                })
            })
        {
            self.rotation = (self.rotation + 90.0) % 360.0;
        }
        if self.pending.is_some() && response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        let mut placement = self.drop.take().filter(|(_, pos)| {
            response.rect.contains(*pos) && ui.ctx().layer_id_at(*pos) == Some(response.layer_id)
        });
        if self.pending.is_some() && response.hovered() {
            let secondary = ui.input(|input| {
                input.events.iter().any(|event| {
                    matches!(event,
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Secondary,
                        pressed: true,
                        ..
                    } if response.rect.contains(*pos))
                })
            });
            if secondary {
                self.cancel();
                self.consuming_secondary = true;
            }
        }
        if placement.is_none() && self.pending.is_some() && response.hovered() {
            let press = ui.input(|input| {
                input.events.iter().find_map(|event| match event {
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        ..
                    } if response.rect.contains(*pos) => Some(*pos),
                    _ => None,
                })
            });
            if let Some(pos) = press {
                placement = self.pending.clone().map(|spec| (spec, pos));
                self.consuming_click = true;
                response.request_focus();
            }
        }
        let mut changed = false;
        if let Some((spec, pos)) = placement {
            let local = pos - response.rect.min;
            let scene = canvas
                .viewport()
                .map_to_circuit(Point::new(f64::from(local.x), f64::from(local.y)));
            let rotation = if self.pending.as_deref() == Some(spec.as_str()) {
                self.rotation
            } else {
                0.0
            };
            if canvas
                .add_component_at_rotated(&spec, scene, rotation)
                .items
            {
                self.library.add_recent(&spec);
                self.error = None;
                self.preview = None;
                changed = true;
            } else {
                self.error = Some(format!(
                    "Cannot add component '{spec}'. Check its catalog resources."
                ));
            }
        }
        let consumed = was_consuming
            || self.consuming_click
            || was_consuming_secondary
            || self.consuming_secondary
            || changed;
        if ui.input(|input| input.pointer.primary_released()) {
            self.consuming_click = false;
        }
        if ui.input(|input| input.pointer.secondary_released()) {
            self.consuming_secondary = false;
        }
        (changed, consumed)
    }

    pub fn take_preview(
        &mut self,
        canvas: &Canvas,
        ui: &egui::Ui,
        response: &egui::Response,
    ) -> Option<(String, Item)> {
        let spec = self.dragging.as_ref().or(self.pending.as_ref())?;
        let pos = ui.ctx().pointer_hover_pos()?;
        if !response.rect.contains(pos) || ui.ctx().layer_id_at(pos) != Some(response.layer_id) {
            return None;
        }
        if self.preview.as_ref().is_none_or(|(cached, item)| {
            cached != spec
                || item
                    .id
                    .rsplit_once('-')
                    .is_some_and(|(prefix, _)| canvas.scene().peek_unique_id(prefix) != item.id)
        }) {
            let Some(item) = canvas.placement_preview(spec) else {
                self.error = Some(format!(
                    "Cannot preview component '{spec}'. Check its catalog resources."
                ));
                return None;
            };
            self.preview = Some((spec.clone(), item));
        }
        let (spec, mut item) = self.preview.take()?;
        let local = pos - response.rect.min;
        let point = to_grid(
            canvas
                .viewport()
                .map_to_circuit(Point::new(f64::from(local.x), f64::from(local.y))),
        );
        item.x = point.x;
        item.y = point.y;
        item.rotation = if self.dragging.is_some() {
            0.0
        } else {
            self.rotation
        };
        Some((spec, item))
    }

    pub fn restore_preview(&mut self, preview: Option<(String, Item)>) {
        if preview.is_some() {
            self.preview = preview;
        }
    }
}
