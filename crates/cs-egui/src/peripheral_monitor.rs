use std::collections::HashSet;
use std::time::{Duration, Instant};

use cs_engine::canvas::Canvas;
use cs_engine::canvas::scene::Part;
use cs_engine::serial::{self, PrintMode};
use eframe::egui;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PortKind {
    Usart,
    Twi,
    Spi,
    Terminal,
    SerialPort,
    Esp01,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonitorPort {
    uid: String,
    pub name: String,
    kind: PortKind,
}

impl MonitorPort {
    fn id(&self) -> String {
        format!("{}:{}", self.uid, self.name)
    }

    fn default_mode(&self) -> PrintMode {
        match self.kind {
            PortKind::Usart | PortKind::Terminal | PortKind::SerialPort | PortKind::Esp01 => {
                PrintMode::Ascii
            }
            PortKind::Twi | PortKind::Spi => PrintMode::Hex,
        }
    }
}

pub fn ports_for(canvas: &Canvas, uid: &str) -> Vec<MonitorPort> {
    let Some(item) = canvas.scene().item_by_id(uid) else {
        return vec![];
    };
    let (kind, name) = match &item.kind {
        Part::SerialTerm(_) => (PortKind::Terminal, "Terminal"),
        Part::SerialPort(_) => (PortKind::SerialPort, "Serial"),
        Part::Esp01(_) => (PortKind::Esp01, "Serial"),
        Part::Mcu(mcu) => {
            return [
                (PortKind::Usart, mcu.mcu.device.usart_names()),
                (PortKind::Twi, mcu.mcu.device.twi_names()),
                (PortKind::Spi, mcu.mcu.device.spi_names()),
            ]
            .into_iter()
            .flat_map(|(kind, names)| {
                names.into_iter().map(move |name| MonitorPort {
                    uid: uid.to_owned(),
                    name,
                    kind,
                })
            })
            .collect();
        }
        _ => return vec![],
    };
    vec![MonitorPort {
        uid: uid.to_owned(),
        name: name.into(),
        kind,
    }]
}

#[derive(Clone, Copy, Debug)]
pub enum SerialOperation {
    Open,
    Close,
    Status,
}

pub struct SerialRequest {
    pub uid: String,
    pub operation: SerialOperation,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LineEnding {
    None,
    Cr,
    Lf,
    CrLf,
}

impl LineEnding {
    fn text(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Cr => "\r",
            Self::Lf => "\n",
            Self::CrLf => "\r\n",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Cr => "CR",
            Self::Lf => "LF",
            Self::CrLf => "CRLF",
        }
    }
}

struct MonitorWindow {
    port: MonitorPort,
    mode: PrintMode,
    paused: bool,
    add_cr: bool,
    text: String,
    byte: String,
    error: Option<String>,
    host_open: Option<bool>,
    last_status: Option<Instant>,
    host_error: Option<String>,
    line_ending: LineEnding,
}

impl MonitorWindow {
    fn new(port: MonitorPort) -> Self {
        let id = port.id();
        serial::ensure_session_with_mode(&id, port.default_mode());
        if port.kind == PortKind::Terminal {
            serial::set_add_cr(&id, false);
        }
        Self {
            port,
            mode: serial::print_mode(&id),
            paused: serial::paused(&id),
            add_cr: serial::add_cr(&id),
            text: String::new(),
            byte: String::new(),
            error: None,
            host_open: None,
            last_status: None,
            host_error: None,
            line_ending: LineEnding::CrLf,
        }
    }

    fn send(&mut self, numeric: bool, running: bool) {
        let id = self.port.id();
        self.error = if !running {
            Some("Sending requires a running, unpaused simulation.".into())
        } else if !matches!(
            self.port.kind,
            PortKind::Usart | PortKind::Terminal | PortKind::SerialPort
        ) {
            Some("This monitor is read-only.".into())
        } else if self.paused {
            Some("Resume capture before sending.".into())
        } else if numeric {
            match self.byte.trim().parse::<u8>() {
                Ok(byte) => {
                    serial::send_value(&id, &byte.to_string());
                    None
                }
                Err(_) => Some("Enter a decimal byte from 0 to 255.".into()),
            }
        } else {
            if self.port.kind == PortKind::Terminal {
                serial::send_text(&id, &format!("{}{}", self.text, self.line_ending.text()));
            } else {
                serial::send_text(&id, &self.text);
            }
            None
        };
    }

    fn ui(&mut self, ui: &mut egui::Ui, running: bool, available: bool) -> Option<SerialRequest> {
        let id = self.port.id();
        let mut request = None;
        if self.port.kind == PortKind::SerialPort {
            ui.horizontal(|ui| {
                let status = match self.host_open {
                    Some(true) => "Host port: open",
                    Some(false) => "Host port: closed",
                    None => "Host port: unavailable",
                };
                ui.label(status);
                let open = self.host_open == Some(true);
                if ui
                    .add_enabled(
                        running && available && self.host_open.is_some(),
                        egui::Button::new(if open {
                            "Close host port"
                        } else {
                            "Open host port"
                        }),
                    )
                    .clicked()
                {
                    request = Some(SerialRequest {
                        uid: self.port.uid.clone(),
                        operation: if open {
                            SerialOperation::Close
                        } else {
                            SerialOperation::Open
                        },
                    });
                }
            });
        }
        ui.horizontal(|ui| {
            ui.label("Display:");
            let previous = self.mode;
            egui::ComboBox::from_id_salt("print_mode")
                .selected_text(self.mode.name())
                .show_ui(ui, |ui| {
                    for mode in [
                        PrintMode::Ascii,
                        PrintMode::Hex,
                        PrintMode::Dec,
                        PrintMode::Oct,
                        PrintMode::Bin,
                    ] {
                        ui.selectable_value(&mut self.mode, mode, mode.name());
                    }
                });
            if self.mode != previous {
                serial::set_print_mode(&id, self.mode);
            }
            if ui.checkbox(&mut self.paused, "Pause capture").changed() {
                serial::set_paused(&id, self.paused);
            }
            if ui.button("Clear").clicked() {
                serial::clear(&id);
            }
        });
        if !available {
            ui.label("This port is no longer available in the circuit.");
        }
        if self.paused {
            ui.label("Capture paused: new bytes are discarded; simulation is unaffected.");
        }
        let (out_label, in_label) = match self.port.kind {
            PortKind::Terminal | PortKind::SerialPort => {
                ("Received from circuit", "Sent to circuit")
            }
            _ => ("TX - sent by device", "RX - received by device"),
        };
        for (label, text, salt) in [
            (out_label, serial::out_text(&id), "tx"),
            (in_label, serial::in_text(&id), "rx"),
        ] {
            ui.label(label);
            egui::ScrollArea::vertical()
                .id_salt(salt)
                .max_height(160.0)
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(egui::RichText::new(text).monospace())
                            .wrap()
                            .selectable(true),
                    );
                });
        }
        ui.small("Display mode changes apply to newly captured bytes.");
        if matches!(
            self.port.kind,
            PortKind::Usart | PortKind::Terminal | PortKind::SerialPort
        ) {
            ui.separator();
            let can_send = running && available && !self.paused;
            ui.add_enabled_ui(can_send, |ui| {
                if self.port.kind == PortKind::Terminal {
                    ui.horizontal(|ui| {
                        ui.label("Line ending:");
                        egui::ComboBox::from_id_salt("line_ending")
                            .selected_text(self.line_ending.name())
                            .show_ui(ui, |ui| {
                                for ending in [
                                    LineEnding::None,
                                    LineEnding::Cr,
                                    LineEnding::Lf,
                                    LineEnding::CrLf,
                                ] {
                                    ui.selectable_value(
                                        &mut self.line_ending,
                                        ending,
                                        ending.name(),
                                    );
                                }
                            });
                    });
                } else if ui.checkbox(&mut self.add_cr, "Append CR to text").changed() {
                    serial::set_add_cr(&id, self.add_cr);
                }
                ui.horizontal(|ui| {
                    ui.label("Text:");
                    let input = ui.text_edit_singleline(&mut self.text);
                    let enter =
                        input.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    if ui.button("Send text").clicked() || enter {
                        self.send(false, can_send);
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Byte (decimal):");
                    let input = ui.text_edit_singleline(&mut self.byte);
                    let enter =
                        input.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    if ui.button("Send byte").clicked() || enter {
                        self.send(true, can_send);
                    }
                });
            });
            if !running {
                ui.small("Sending is enabled while simulation is running, not paused.");
            }
        } else {
            ui.small("Device monitor (read-only).");
        }
        if let Some(error) = &self.error {
            ui.label(format!("Error: {error}"));
        }
        if let Some(error) = &self.host_error {
            ui.label(format!("Host port error: {error}"));
        }
        request
    }
}

#[derive(Default)]
pub struct PeripheralMonitors {
    windows: Vec<MonitorWindow>,
    sessions: HashSet<String>,
}

impl PeripheralMonitors {
    pub fn open(&mut self, port: MonitorPort) {
        if !self.windows.iter().any(|window| window.port == port) {
            self.sessions.insert(port.id());
            self.windows.push(MonitorWindow::new(port));
        }
    }

    pub fn close_all(&mut self) {
        for id in self.sessions.drain() {
            serial::remove_session(&id);
        }
        self.windows.clear();
    }

    pub fn prepare_run(&mut self, canvas: &Canvas) {
        for id in self.sessions.drain() {
            serial::remove_session(&id);
        }
        for window in &mut self.windows {
            window.paused = false;
            window.error = None;
            window.host_error = None;
            self.sessions.insert(window.port.id());
        }
        let mut has_mcu = false;
        for item in canvas.scene().items() {
            if !matches!(
                item.kind,
                Part::Mcu(_) | Part::SerialTerm(_) | Part::SerialPort(_) | Part::Esp01(_)
            ) {
                continue;
            }
            has_mcu = true;
            self.sessions.insert(item.id.clone());
            serial::remove_session(&item.id);
            for port in ports_for(canvas, &item.id) {
                let id = port.id();
                self.sessions.insert(id.clone());
                serial::remove_session(&id);
                let window = self.windows.iter().find(|window| window.port == port);
                serial::set_print_mode(
                    &id,
                    window.map_or(port.default_mode(), |window| window.mode),
                );
                serial::set_add_cr(
                    &id,
                    window.is_some_and(|window| {
                        window.port.kind != PortKind::Terminal && window.add_cr
                    }),
                );
            }
        }
        if has_mcu {
            self.sessions.insert("default".into());
            serial::remove_session("default");
        }
    }

    pub fn serial_status(
        &mut self,
        uid: &str,
        open: bool,
        operation: SerialOperation,
        error: Option<String>,
    ) {
        for window in &mut self.windows {
            if window.port.uid == uid && window.port.kind == PortKind::SerialPort {
                window.host_open = Some(open);
                if error.is_some() || !matches!(operation, SerialOperation::Status) {
                    window.host_error = error.clone();
                }
            }
        }
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        canvas: &Canvas,
        running: bool,
    ) -> Vec<SerialRequest> {
        let mut requests = Vec::new();
        if !self.windows.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        self.windows.retain_mut(|window| {
            let id = window.port.id();
            let available = ports_for(canvas, &window.port.uid).contains(&window.port);
            let mut open = true;
            if window.port.kind == PortKind::SerialPort {
                if !running {
                    window.host_open = None;
                    window.last_status = None;
                } else if window
                    .last_status
                    .is_none_or(|last| last.elapsed() >= Duration::from_secs(1))
                {
                    requests.push(SerialRequest {
                        uid: window.port.uid.clone(),
                        operation: SerialOperation::Status,
                    });
                    window.last_status = Some(Instant::now());
                }
            }
            egui::Window::new(&id)
                .id(egui::Id::new(("peripheral_monitor", &id)))
                .open(&mut open)
                .default_width(540.0)
                .show(ctx, |ui| {
                    if let Some(request) = window.ui(ui, running, available) {
                        requests.push(request);
                    }
                });
            if !open {
                serial::set_paused(&id, false);
            }
            open
        });
        requests
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::tests::{painted_text, text_position};

    #[test]
    fn serial_components_have_isolated_monitors_and_terminal_line_endings() {
        let mut canvas = Canvas::new();
        canvas
            .load_circ1(
                r#"<circuit version="1.0.0">
<item itemtype="SerialTerm" CircId="terminal-ui-1" />
<item itemtype="SerialTerm" CircId="terminal-ui-2" />
<item itemtype="SerialPort" CircId="serial-ui-1" />
<item itemtype="Esp01" CircId="esp-ui-1" />
</circuit>"#,
                None,
            )
            .unwrap();
        let terminal = ports_for(&canvas, "terminal-ui-1").remove(0);
        let other = ports_for(&canvas, "terminal-ui-2").remove(0);
        let host = ports_for(&canvas, "serial-ui-1").remove(0);
        let esp = ports_for(&canvas, "esp-ui-1").remove(0);
        assert_eq!(terminal.id(), "terminal-ui-1:Terminal");
        assert_eq!(host.kind, PortKind::SerialPort);
        assert_eq!(esp.kind, PortKind::Esp01);
        let mut monitors = PeripheralMonitors::default();
        monitors.prepare_run(&canvas);
        monitors.open(terminal.clone());
        monitors.open(other.clone());
        monitors.open(host.clone());
        monitors.open(esp.clone());
        monitors.windows[0].text = "AT".into();
        monitors.windows[0].send(false, true);
        assert_eq!(serial::take_send(&terminal.id()), b"AT\r\n");
        assert!(serial::take_send(&other.id()).is_empty());
        monitors.windows[0].line_ending = LineEnding::Lf;
        monitors.windows[0].send(false, true);
        assert_eq!(serial::take_send(&terminal.id()), b"AT\n");
        monitors.windows[3].send(false, true);
        assert!(monitors.windows[3].error.is_some());
        monitors.serial_status(
            "serial-ui-1",
            false,
            SerialOperation::Open,
            Some("bad port".into()),
        );
        assert_eq!(monitors.windows[2].host_error.as_deref(), Some("bad port"));
        monitors.serial_status("serial-ui-1", false, SerialOperation::Status, None);
        assert!(monitors.windows[2].host_error.is_some());
        monitors.serial_status("serial-ui-1", true, SerialOperation::Open, None);
        assert!(monitors.windows[2].host_error.is_none());
        monitors.close_all();
    }

    #[test]
    fn monitor_windows_show_target_logs_validate_input_and_reset_pending_sends() {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("cs-engine")
            .join("tests")
            .join("fixtures")
            .join("components")
            .join("AVR")
            .join("AVR")
            .join("register_test.sim1");
        let mut canvas = Canvas::new();
        canvas
            .load_circ1(
                r#"<circuit version="1.0.0">
    <item itemtype="Mcu" CircId="mega328-peripheral-1" />
    <item itemtype="Mcu" CircId="mega328-peripheral-2" />
    </circuit>"#,
                Some(fixture.to_string_lossy().into_owned()),
            )
            .unwrap();
        let first = ports_for(&canvas, "mega328-peripheral-1");
        let second = ports_for(&canvas, "mega328-peripheral-2");
        let uart = first
            .iter()
            .find(|port| port.kind == PortKind::Usart)
            .unwrap()
            .clone();
        let twi = second
            .iter()
            .find(|port| port.kind == PortKind::Twi)
            .unwrap()
            .clone();
        let spi = first
            .iter()
            .find(|port| port.kind == PortKind::Spi)
            .unwrap()
            .clone();
        let mut monitors = PeripheralMonitors::default();
        monitors.prepare_run(&canvas);
        monitors.open(uart.clone());
        monitors.open(uart.clone());
        assert_eq!(monitors.windows.len(), 1);
        serial::publish_out(&uart.id(), b'A');
        serial::publish_in(&uart.id(), b'B');
        let ctx = egui::Context::default();
        let frame = |monitors: &mut PeripheralMonitors, running, events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1200.0, 900.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    monitors.show(ctx, &canvas, running);
                },
            )
        };
        frame(&mut monitors, false, vec![]);
        let output = frame(&mut monitors, false, vec![]);
        let text = painted_text(&output);
        assert!(text.iter().any(|text| text == "A"));
        assert!(text.iter().any(|text| text == "B"));
        let send = text_position(&output, "Send byte");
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
        monitors.windows[0].byte = "65".into();
        frame(&mut monitors, false, click(send, true));
        frame(&mut monitors, false, click(send, false));
        assert!(serial::take_send(&uart.id()).is_empty());
        monitors.windows[0].byte = "256".into();
        let output = frame(&mut monitors, true, vec![]);
        let send = text_position(&output, "Send byte");
        frame(&mut monitors, true, click(send, true));
        frame(&mut monitors, true, click(send, false));
        assert!(monitors.windows[0].error.is_some());
        assert!(serial::take_send(&uart.id()).is_empty());
        let output = frame(&mut monitors, true, vec![]);
        assert!(
            painted_text(&output)
                .iter()
                .any(|text| text.contains("0 to 255"))
        );
        monitors.windows[0].byte = "255".into();
        let output = frame(&mut monitors, true, vec![]);
        let send = text_position(&output, "Send byte");
        frame(&mut monitors, true, click(send, true));
        frame(&mut monitors, true, click(send, false));
        assert!(monitors.windows[0].error.is_none());
        assert_eq!(serial::take_send(&uart.id()), [255]);
        assert!(serial::take_send(&second[0].id()).is_empty());
        monitors.windows[0].add_cr = true;
        serial::set_add_cr(&uart.id(), true);
        monitors.windows[0].text = "hello".into();
        monitors.windows[0].send(false, true);
        assert_eq!(serial::take_send(&uart.id()), b"hello\r");
        monitors.open(twi.clone());
        monitors.open(spi.clone());
        for port in [&twi, &spi] {
            serial::publish_out(&port.id(), 0xA5);
            serial::publish_in(&port.id(), 0x5A);
            assert_eq!(serial::out_text(&port.id()), "A5 ");
            assert_eq!(serial::in_text(&port.id()), "5A ");
        }
        monitors.windows[1].byte = "65".into();
        monitors.windows[1].send(true, true);
        assert!(monitors.windows[1].error.is_some());
        assert!(serial::take_send(&twi.id()).is_empty());
        monitors.windows[0].send(false, true);
        monitors.windows[0].mode = PrintMode::Hex;
        monitors.windows[0].paused = true;
        serial::set_paused(&uart.id(), true);
        monitors.prepare_run(&canvas);
        assert!(serial::out_text(&uart.id()).is_empty());
        assert!(serial::in_text(&uart.id()).is_empty());
        assert!(serial::take_send(&uart.id()).is_empty());
        assert!(serial::out_text(&spi.id()).is_empty());
        assert!(!monitors.windows[0].paused);
        assert!(!serial::paused(&uart.id()));
        assert_eq!(serial::print_mode(&uart.id()), PrintMode::Hex);
        assert!(serial::add_cr(&uart.id()));
        serial::send_text(&uart.id(), "stale");
        canvas.scene_mut().select_only(0);
        canvas.delete_selected();
        monitors.prepare_run(&canvas);
        assert!(serial::take_send(&uart.id()).is_empty());
        monitors.close_all();
        assert!(monitors.windows.is_empty());
    }
}
