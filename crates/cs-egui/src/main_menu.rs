use cs_engine::i18n;
use eframe::egui;

use crate::editor_menu::EditorCommand;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FileAction {
    New,
    Open,
    Save,
    SaveAs,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MainMenuAction {
    File(FileAction),
    Import,
    ExportImage,
    AppSettings,
    Quit,
    Edit(EditorCommand),
    SelectAll,
    ZoomIn,
    ZoomOut,
    ZoomFit,
    ToggleGrid,
    ToggleConsole,
    ToggleMonitor,
    CircuitSettings,
    AcSweep,
    DcSweep,
    ToggleAnimateLogic,
    ToggleAnimateCurrent,
    Start,
    PauseResume,
    Stop,
}

#[derive(Default)]
pub(super) struct MainMenuState {
    pub(super) can_open: bool,
    pub(super) can_edit: bool,
    pub(super) can_save: bool,
    pub(super) has_document: bool,
    pub(super) has_selection: bool,
    pub(super) has_item: bool,
    pub(super) can_undo: bool,
    pub(super) can_redo: bool,
    pub(super) show_grid: bool,
    pub(super) show_console: bool,
    pub(super) show_monitor: bool,
    pub(super) running: bool,
    pub(super) started: bool,
    pub(super) paused: bool,
    pub(super) stopping: bool,
    pub(super) animate_logic: bool,
    pub(super) animate_current: bool,
}

pub(super) fn file_shortcut(
    ctx: &egui::Context,
    canvas_focused: bool,
    state: &MainMenuState,
) -> Option<FileAction> {
    if (ctx.wants_keyboard_input() && !canvas_focused) || ctx.is_context_menu_open() {
        return None;
    }
    ctx.input(|input| {
        if !input.focused {
            return None;
        }
        input.events.iter().find_map(|event| match event {
            egui::Event::Key {
                key,
                pressed: true,
                repeat: false,
                modifiers,
                ..
            } if modifiers.command && !modifiers.alt => match (key, modifiers.shift) {
                (egui::Key::N, false) if state.can_open => Some(FileAction::New),
                (egui::Key::O, false) if state.can_open => Some(FileAction::Open),
                (egui::Key::S, false) if state.can_save => Some(FileAction::Save),
                (egui::Key::S, true) if state.can_edit && state.has_document => {
                    Some(FileAction::SaveAs)
                }
                _ => None,
            },
            _ => None,
        })
    })
}

pub(super) fn show(ui: &mut egui::Ui, state: &MainMenuState) -> Option<MainMenuAction> {
    fn item(
        ui: &mut egui::Ui,
        label: &str,
        shortcut: &str,
        enabled: bool,
        action: MainMenuAction,
        selected: &mut Option<MainMenuAction>,
    ) {
        if ui
            .add_enabled(enabled, egui::Button::new(label).shortcut_text(shortcut))
            .clicked()
        {
            *selected = Some(action);
            ui.close_menu();
        }
    }

    let mut selected = None;
    egui::menu::bar(ui, |ui| {
        ui.menu_button("File", |ui| {
            item(
                ui,
                "New Circuit",
                "Ctrl+N",
                state.can_open,
                MainMenuAction::File(FileAction::New),
                &mut selected,
            );
            item(
                ui,
                "Open...",
                "Ctrl+O",
                state.can_open,
                MainMenuAction::File(FileAction::Open),
                &mut selected,
            );
            item(
                ui,
                "Save",
                "Ctrl+S",
                state.can_save,
                MainMenuAction::File(FileAction::Save),
                &mut selected,
            );
            item(
                ui,
                "Save As...",
                "Ctrl+Shift+S",
                state.can_edit && state.has_document,
                MainMenuAction::File(FileAction::SaveAs),
                &mut selected,
            );
            item(
                ui,
                "Import Circuit...",
                "",
                state.can_edit && state.has_document,
                MainMenuAction::Import,
                &mut selected,
            );
            item(
                ui,
                "Save Circuit as Image...",
                "",
                state.can_edit && state.has_document,
                MainMenuAction::ExportImage,
                &mut selected,
            );
            ui.separator();
            item(
                ui,
                "Settings...",
                "",
                state.can_open,
                MainMenuAction::AppSettings,
                &mut selected,
            );
            item(ui, "Quit", "", true, MainMenuAction::Quit, &mut selected);
        });
        ui.menu_button("Edit", |ui| {
            for (label, shortcut, command, enabled) in [
                ("Undo", "Ctrl+Z", EditorCommand::Undo, state.can_undo),
                ("Redo", "Ctrl+Y", EditorCommand::Redo, state.can_redo),
                ("Cut", "Ctrl+X", EditorCommand::Cut, state.has_item),
                ("Copy", "Ctrl+C", EditorCommand::Copy, state.has_item),
                ("Paste", "Ctrl+V", EditorCommand::RequestPaste, true),
                ("Delete", "Del", EditorCommand::Remove, state.has_selection),
                (
                    "Rotate CW",
                    "Ctrl+R",
                    EditorCommand::RotateCw,
                    state.has_item,
                ),
                (
                    "Rotate CCW",
                    "Ctrl+Shift+R",
                    EditorCommand::RotateCcw,
                    state.has_item,
                ),
                ("Rotate 180", "", EditorCommand::Rotate180, state.has_item),
                (
                    "Vertical Mirror",
                    "Ctrl+L",
                    EditorCommand::MirrorVertical,
                    state.has_item,
                ),
                (
                    "Horizontal Mirror",
                    "Ctrl+Shift+L",
                    EditorCommand::MirrorHorizontal,
                    state.has_item,
                ),
                (
                    "Properties...",
                    "Ctrl+E",
                    EditorCommand::Properties,
                    state.has_item,
                ),
            ] {
                item(
                    ui,
                    label,
                    shortcut,
                    state.can_edit && enabled,
                    MainMenuAction::Edit(command),
                    &mut selected,
                );
            }
            item(
                ui,
                "Select All",
                "",
                state.can_edit && state.has_document,
                MainMenuAction::SelectAll,
                &mut selected,
            );
        });
        ui.menu_button("View", |ui| {
            for (label, action) in [
                ("Zoom In", MainMenuAction::ZoomIn),
                ("Zoom Out", MainMenuAction::ZoomOut),
                ("Zoom to Fit", MainMenuAction::ZoomFit),
            ] {
                item(ui, label, "", state.has_document, action, &mut selected);
            }
            ui.separator();
            for (label, checked, action) in [
                ("Show Grid", state.show_grid, MainMenuAction::ToggleGrid),
                ("Console", state.show_console, MainMenuAction::ToggleConsole),
                (
                    "MCU monitor",
                    state.show_monitor,
                    MainMenuAction::ToggleMonitor,
                ),
            ] {
                if ui.selectable_label(checked, label).clicked() {
                    selected = Some(action);
                    ui.close_menu();
                }
            }
        });
        ui.menu_button("Simulation", |ui| {
            item(
                ui,
                "Circuit Settings...",
                "",
                state.can_edit && state.has_document,
                MainMenuAction::CircuitSettings,
                &mut selected,
            );
            item(
                ui,
                &i18n::tr("AC Sweep..."),
                "",
                state.can_open && state.has_document,
                MainMenuAction::AcSweep,
                &mut selected,
            );
            item(
                ui,
                &i18n::tr("DC Parameter Sweep..."),
                "",
                state.can_open && state.has_document,
                MainMenuAction::DcSweep,
                &mut selected,
            );
            ui.separator();
            item(
                ui,
                "Run",
                "",
                !state.running && state.can_edit && state.has_document,
                MainMenuAction::Start,
                &mut selected,
            );
            item(
                ui,
                if state.paused { "Resume" } else { "Pause" },
                "",
                state.running && state.started && !state.stopping,
                MainMenuAction::PauseResume,
                &mut selected,
            );
            item(
                ui,
                "Stop",
                "",
                state.running && !state.stopping,
                MainMenuAction::Stop,
                &mut selected,
            );
            ui.separator();
            for (label, checked, action) in [
                (
                    "Animate Logic",
                    state.animate_logic,
                    MainMenuAction::ToggleAnimateLogic,
                ),
                (
                    "Animate Current Flow",
                    state.animate_current,
                    MainMenuAction::ToggleAnimateCurrent,
                ),
            ] {
                let mut value = checked;
                if ui
                    .add_enabled(
                        state.can_open && state.has_document && !state.stopping,
                        egui::Checkbox::new(&mut value, i18n::tr(label)),
                    )
                    .clicked()
                {
                    selected = Some(action);
                    ui.close_menu();
                }
            }
        });
    });
    selected
}
