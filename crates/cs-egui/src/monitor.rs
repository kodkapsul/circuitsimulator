use cs_engine::memdata::{self, MEMORY_ROW_BYTES};
use cs_engine::theme::ColorTheme;
use eframe::egui;

use crate::simulation::{RegisterSnapshot, RegisterValue};
use crate::theme_color;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum MonitorTab {
    Watch,
    Registers,
    #[default]
    Ram,
    Flash,
    Eeprom,
}

#[derive(PartialEq, Eq)]
pub(super) struct WatchedRegister {
    pub(super) name: String,
    pub(super) address: u16,
}

fn register_row(
    ui: &mut egui::Ui,
    name: &str,
    address: u16,
    value: Option<u8>,
    action: &str,
) -> bool {
    ui.label(name);
    ui.monospace(format!("0x{address:04X}"));
    match value {
        Some(value) => ui.monospace(format!("0x{value:02X}")),
        None => ui.label("Unavailable"),
    };
    let clicked = ui.button(action).clicked();
    ui.end_row();
    clicked
}

pub(super) fn register_table(
    ui: &mut egui::Ui,
    registers: &[RegisterValue],
    filter: &str,
    watched: &mut Vec<WatchedRegister>,
) {
    let filter = filter.trim().to_ascii_lowercase();
    egui::ScrollArea::vertical()
        .id_salt("mcu_registers")
        .show(ui, |ui| {
            egui::Grid::new("mcu_registers_grid")
                .striped(true)
                .show(ui, |ui| {
                    ui.strong("Register");
                    ui.strong("Address");
                    ui.strong("Value");
                    ui.end_row();
                    for register in registers {
                        if !filter.is_empty()
                            && !register.name.to_ascii_lowercase().contains(&filter)
                        {
                            continue;
                        }
                        let index = watched.iter().position(|entry| {
                            entry.name == register.name && entry.address == register.address
                        });
                        let action = if index.is_some() { "Remove" } else { "Watch" };
                        if register_row(
                            ui,
                            &register.name,
                            register.address,
                            register.value,
                            action,
                        ) {
                            if let Some(index) = index {
                                watched.remove(index);
                            } else {
                                watched.push(WatchedRegister {
                                    name: register.name.clone(),
                                    address: register.address,
                                });
                            }
                        }
                    }
                });
        });
}

pub(super) fn watch_table(
    ui: &mut egui::Ui,
    registers: &[RegisterValue],
    watched: &mut Vec<WatchedRegister>,
) {
    if watched.is_empty() {
        ui.label("Add registers from the Registers tab.");
        return;
    }
    let mut remove = None;
    egui::ScrollArea::vertical()
        .id_salt("mcu_watch")
        .show(ui, |ui| {
            egui::Grid::new("mcu_watch_grid")
                .striped(true)
                .show(ui, |ui| {
                    ui.strong("Register");
                    ui.strong("Address");
                    ui.strong("Value");
                    ui.end_row();
                    for (index, entry) in watched.iter().enumerate() {
                        let value = registers
                            .iter()
                            .find(|register| {
                                register.name == entry.name && register.address == entry.address
                            })
                            .and_then(|register| register.value);
                        if register_row(ui, &entry.name, entry.address, value, "Remove") {
                            remove = Some(index);
                        }
                    }
                });
        });
    if let Some(index) = remove {
        watched.remove(index);
    }
}

pub(super) fn memory_grid(ui: &mut egui::Ui, data: &[u8], id: &str) {
    memory_grid_selectable(ui, data, id, None);
}

/// Büyük belleklerde yalnızca görünen satırları çizerek pencerenin maliyetini sınırlar.
pub(super) fn memory_grid_selectable(
    ui: &mut egui::Ui,
    data: &[u8],
    id: &str,
    mut selected: Option<&mut usize>,
) {
    if data.is_empty() {
        ui.label("Memory is not available for this device.");
        return;
    }
    let row_height = ui.text_style_height(&egui::TextStyle::Monospace) + 4.0;
    let rows = data.len().div_ceil(MEMORY_ROW_BYTES);
    let address_width = if selected.is_some() { 76.0 } else { 60.0 };
    egui::ScrollArea::both()
        .id_salt(id)
        .auto_shrink([false, false])
        .show_rows(ui, row_height, rows + 1, |ui, range| {
            for row in range {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if row == 0 {
                        ui.add_sized([address_width, row_height], egui::Label::new(""));
                        for col in 0..MEMORY_ROW_BYTES {
                            ui.add_sized(
                                [24.0, row_height],
                                egui::Label::new(
                                    egui::RichText::new(format!("{col:02X}"))
                                        .monospace()
                                        .strong(),
                                ),
                            );
                        }
                        if selected.is_some() {
                            ui.label("ASCII");
                        }
                    } else {
                        let memory = memdata::memory_row(data, row - 1);
                        ui.add_sized(
                            [address_width, row_height],
                            egui::Label::new(
                                egui::RichText::new(format!("0x{:04X}", memory.address))
                                    .monospace()
                                    .strong(),
                            ),
                        );
                        for (col, byte) in memory.bytes.iter().copied().enumerate() {
                            let text = byte.map(|value| format!("{value:02X}")).unwrap_or_default();
                            if let Some(selected) = selected.as_deref_mut() {
                                let address = memory.address + col;
                                let response = ui
                                    .add_enabled_ui(byte.is_some(), |ui| {
                                        ui.add_sized(
                                            [24.0, row_height],
                                            egui::Button::new(
                                                egui::RichText::new(text).monospace(),
                                            )
                                            .frame(false)
                                            .selected(*selected == address),
                                        )
                                    })
                                    .inner;
                                if response.clicked() {
                                    *selected = address;
                                }
                            } else {
                                ui.add_sized(
                                    [24.0, row_height],
                                    egui::Label::new(egui::RichText::new(text).monospace()),
                                );
                            }
                        }
                        if selected.is_some() {
                            let ascii: String = memory
                                .bytes
                                .iter()
                                .flatten()
                                .map(|byte| {
                                    if byte.is_ascii_graphic() || *byte == b' ' {
                                        *byte as char
                                    } else {
                                        '.'
                                    }
                                })
                                .collect();
                            ui.monospace(ascii);
                        }
                    }
                });
            }
        });
}

pub(super) fn flash_grid(
    ui: &mut egui::Ui,
    snapshot: &RegisterSnapshot,
    byte_pc: bool,
    follow_pc: bool,
) {
    if snapshot.flash.is_empty() {
        ui.label("Flash is not available for this device.");
        return;
    }
    const WORDS_PER_ROW: usize = 8;
    let row_height = ui.text_style_height(&egui::TextStyle::Monospace) + 4.0;
    let rows = snapshot.flash.len().div_ceil(WORDS_PER_ROW);
    let multiplier = if byte_pc {
        usize::from(snapshot.word_size.max(1))
    } else {
        1
    };
    let mut scroll = egui::ScrollArea::both()
        .id_salt("mcu_flash")
        .auto_shrink([false, false]);
    if follow_pc {
        if let Some(pc) = snapshot.pc {
            let row = pc as usize / WORDS_PER_ROW + 1;
            scroll = scroll
                .vertical_scroll_offset(row as f32 * (row_height + ui.spacing().item_spacing.y));
        }
    }
    scroll.show_rows(ui, row_height, rows + 1, |ui, range| {
        for row in range {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let base = row.saturating_sub(1) * WORDS_PER_ROW;
                let address = if row == 0 {
                    String::new()
                } else {
                    format!("0x{:04X}", base * multiplier)
                };
                ui.add_sized(
                    [70.0, row_height],
                    egui::Label::new(egui::RichText::new(address).monospace().strong()),
                );
                for col in 0..WORDS_PER_ROW {
                    let text = if row == 0 {
                        format!("{:02X}", col * multiplier)
                    } else {
                        snapshot
                            .flash
                            .get(base + col)
                            .map(|word| format!("{word:04X}"))
                            .unwrap_or_default()
                    };
                    let mut text = egui::RichText::new(text).monospace();
                    if row > 0 && snapshot.pc.is_some_and(|pc| pc as usize == base + col) {
                        let palette = ColorTheme::qt_palette(ui.visuals().dark_mode);
                        text = text
                            .background_color(theme_color(palette.highlight))
                            .color(theme_color(palette.highlighted_text));
                    }
                    ui.add_sized([48.0, row_height], egui::Label::new(text));
                }
            });
        }
    });
}
