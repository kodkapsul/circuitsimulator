use std::collections::HashMap;
use std::path::PathBuf;

use cs_engine::canvas::scene::Part;
use cs_engine::canvas::{Canvas, Item, PropRow};
use cs_engine::i18n;
use cs_engine::logging;
use cs_engine::subcircuit;
use cs_engine::theme::ColorTheme;
use eframe::egui;

use crate::{component_library, file_actions, theme_color};

include!(env!("CS_UI_ICONS"));

#[derive(Default)]
pub(super) struct PropertyEditor {
    pub(super) uid: String,
    pub(super) drafts: HashMap<String, String>,
    pub(super) label_draft: Option<String>,
    pub(super) error: Option<String>,
    firmware_icon: Option<Result<egui::TextureHandle, String>>,
}

pub(super) struct InspectorRow {
    definition: PropRow,
    pub(super) name: String,
    value: Option<String>,
    editable: bool,
    pub(super) can_show: bool,
}

pub(super) struct InspectorGroup {
    pub(super) name: String,
    pub(super) rows: Vec<InspectorRow>,
}

fn firmware_file_button(ui: &mut egui::Ui, editor: &mut PropertyEditor) -> egui::Response {
    let icon = editor.firmware_icon.get_or_insert_with(|| {
        let result = UI_ICONS
            .iter()
            .find_map(|(name, bytes)| (*name == "file_open.svg").then_some(*bytes))
            .ok_or_else(|| "UI icon not found: file_open.svg".to_owned())
            .and_then(|bytes| component_library::rasterize_svg("file_open.svg", bytes, 32))
            .map(|image| {
                ui.ctx().load_texture(
                    "property-icon:file_open.svg",
                    image,
                    egui::TextureOptions::LINEAR,
                )
            });
        if let Err(error) = &result {
            logging::log_default(error);
        }
        result
    });
    let button = match icon {
        Ok(icon) => {
            let color = theme_color(ColorTheme::qt_palette(ui.visuals().dark_mode).button_text);
            let image = egui::Image::new((icon.id(), egui::vec2(16.0, 16.0))).tint(color);
            egui::Button::image(image)
        }
        Err(error) => {
            ui.label(format!("Icon error: {error}"));
            egui::Button::new("Choose file...")
        }
    };
    ui.add(button).on_hover_text("Choose firmware file")
}

/// Alt devrenin yalnız dışarı açılmış özelliklerini kendi gruplarıyla ekler.
pub(super) fn inspector_groups(item: &Item) -> Vec<InspectorGroup> {
    let mut groups: Vec<_> = item
        .prop_groups()
        .into_iter()
        .map(|group| InspectorGroup {
            name: i18n::tr(group.name),
            rows: group
                .rows
                .into_iter()
                .filter(|row| row.visible)
                .map(|row| InspectorRow {
                    name: row.name.to_string(),
                    value: item.prop_text(row.name),
                    editable: item.kind.is_prop_persisted_or_updating(row.name),
                    can_show: !matches!(&item.kind, Part::Tunnel(_)) || row.name != "Name",
                    definition: row,
                })
                .collect(),
        })
        .collect();
    if let Part::Subcircuit(subc) = &item.kind {
        let primary_mcu = subcircuit::primary_nested_mcu_id(&subc.nested_src);
        for exposed in subcircuit::exposed_items(&subc.nested_src) {
            let rows = exposed
                .part
                .prop_groups()
                .into_iter()
                .flat_map(|group| group.rows)
                .filter(|row| row.visible && exposed.part.is_prop_persisted_or_updating(row.name))
                .filter(|row| {
                    row.name != "Program" || primary_mcu.as_deref() != Some(&exposed.circ_id)
                })
                .map(|row| InspectorRow {
                    name: format!("exposed:{}:{}", exposed.circ_id, row.name),
                    value: exposed.part.get_prop_text(row.name),
                    editable: true,
                    can_show: false,
                    definition: row,
                })
                .collect();
            groups.push(InspectorGroup {
                name: exposed.label,
                rows,
            });
        }
    }
    groups
}

pub(super) fn properties_contents(
    ui: &mut egui::Ui,
    canvas: &mut Canvas,
    editor: &mut PropertyEditor,
) -> bool {
    properties_contents_with_picker(ui, canvas, editor, file_actions::pick_firmware_file)
}

pub(super) fn properties_contents_with_picker(
    ui: &mut egui::Ui,
    canvas: &mut Canvas,
    editor: &mut PropertyEditor,
    mut pick_firmware: impl FnMut() -> Option<PathBuf>,
) -> bool {
    ui.label("Press Enter or Apply to change a value.");
    ui.separator();
    let Some(item) = canvas.scene().items().iter().find(|item| item.selected) else {
        ui.label("Double-click a component while the simulation is stopped.");
        return false;
    };
    if editor.uid != item.id {
        editor.uid = item.id.clone();
        editor.drafts.clear();
        editor.label_draft = None;
        editor.error = None;
    }
    let uid = item.id.clone();
    ui.strong(&uid);
    ui.label(i18n::tr(item.type_name()));
    let label = item.label.clone();
    let mut show_id = item.show_id;
    let show_val = item.show_val;
    let show_prop = item.show_prop.clone();
    let has_firmware = matches!(
        &item.kind,
        Part::Mcu(_) | Part::QemuDevice(_) | Part::Subcircuit(_)
    );
    let groups = inspector_groups(item);
    let mut edit = None;
    let mut label_edit = None;
    let mut show_id_edit = None;
    let mut show_val_edit = None;
    if let Some(error) = &editor.error {
        ui.label(format!("Error: {error}"));
    }
    egui::ScrollArea::vertical().show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label("Label");
            let mut draft = editor.label_draft.take().unwrap_or_else(|| label.clone());
            let response = ui.add(egui::TextEdit::singleline(&mut draft).desired_width(140.0));
            let enter =
                response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            if (ui.button("Apply").clicked() || enter) && draft != label {
                label_edit = Some(draft.clone());
            } else if draft != label {
                editor.label_draft = Some(draft);
            }
            if ui
                .checkbox(&mut show_id, "Show")
                .on_hover_text("Show label on canvas")
                .changed()
            {
                show_id_edit = Some(show_id);
            }
        });
        for (group_index, group) in groups.into_iter().enumerate() {
            if group.rows.is_empty() {
                continue;
            }
            ui.separator();
            ui.strong(group.name);
            egui::Grid::new(("inspector", &uid, group_index))
                .num_columns(2)
                .striped(true)
                .show(ui, |ui| {
                    for inspector_row in group.rows {
                        let row = inspector_row.definition;
                        let name = inspector_row.name;
                        ui.label(i18n::tr(row.caption));
                        let Some(value) = inspector_row.value else {
                            ui.label("Unavailable");
                            ui.end_row();
                            continue;
                        };
                        ui.horizontal(|ui| {
                            if !row.enabled || !inspector_row.editable {
                                ui.label(&value);
                                if row.enabled && !inspector_row.editable {
                                    ui.label("(runtime only)");
                                }
                            } else if row.kind == "bool" {
                                match value.as_str() {
                                    "true" | "1" | "false" | "0" => {
                                        let mut checked = value == "true" || value == "1";
                                        if ui.checkbox(&mut checked, "").changed() {
                                            edit = Some((name.clone(), checked.to_string()));
                                        }
                                    }
                                    _ => {
                                        ui.label("Unavailable");
                                    }
                                }
                            } else if row.kind == "enum" && !row.options.is_empty() {
                                let mut selected = value.clone();
                                egui::ComboBox::from_id_salt((&uid, &name))
                                    .selected_text(i18n::tr(&selected))
                                    .show_ui(ui, |ui| {
                                        for option in &row.options {
                                            ui.selectable_value(
                                                &mut selected,
                                                option.clone(),
                                                i18n::tr(option),
                                            );
                                        }
                                    });
                                if selected != value {
                                    edit = Some((name.clone(), selected));
                                }
                            } else {
                                let mut draft =
                                    editor.drafts.remove(&name).unwrap_or_else(|| value.clone());
                                let response = ui.add(
                                    egui::TextEdit::singleline(&mut draft).desired_width(140.0),
                                );
                                let enter = response.lost_focus()
                                    && ui.input(|input| input.key_pressed(egui::Key::Enter));
                                if (ui.button("Apply").clicked() || enter) && draft != value {
                                    edit = Some((name.clone(), draft.clone()));
                                }
                                if has_firmware
                                    && name == "Program"
                                    && firmware_file_button(ui, editor).clicked()
                                    && let Some(path) = pick_firmware()
                                {
                                    match path.to_str() {
                                        Some(path) => {
                                            draft = path.to_owned();
                                            if draft != value {
                                                edit = Some((name.clone(), draft.clone()));
                                            }
                                        }
                                        None => {
                                            editor.error =
                                                Some("Firmware path is not valid Unicode".into());
                                        }
                                    }
                                }
                                if draft != value {
                                    editor.drafts.insert(name.clone(), draft);
                                }
                            }
                            if inspector_row.can_show
                                && !row.name.is_empty()
                                && row.kind != "path"
                                && row.kind != "bool"
                            {
                                let mut checked = show_val && show_prop == name;
                                if ui
                                    .checkbox(&mut checked, "Show")
                                    .on_hover_text("Show value on canvas")
                                    .changed()
                                {
                                    show_val_edit = Some((name.clone(), checked));
                                }
                            }
                        });
                        ui.end_row();
                    }
                });
        }
    });
    if let Some(label) = label_edit {
        editor.error = None;
        return canvas.set_prop_label_for(&uid, label).history;
    }
    if let Some(show) = show_id_edit {
        return canvas.set_prop_show_id_for(&uid, show).history;
    }
    if let Some((name, show)) = show_val_edit {
        return canvas.set_show_prop_for(&uid, name, show).history;
    }
    if let Some((name, value)) = edit {
        match canvas.try_set_prop_text_for(&uid, name.clone(), value) {
            Ok(_) => {
                editor.drafts.remove(&name);
                editor.error = None;
                return true;
            }
            Err(error) => editor.error = Some(error.to_string()),
        }
    }
    false
}
