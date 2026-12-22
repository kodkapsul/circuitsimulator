use std::fmt;
use std::time::{Duration, Instant};

use rustc_hash::FxHashMap;

use crate::digital::EventTarget;
use crate::elements::Kind;
use crate::serial::SerialLink;
use crate::{Error, Result};

use super::Circuit;

#[derive(Default)]
pub(super) struct SerialLinks {
    links: FxHashMap<String, SerialLink>,
    auto_opened: bool,
    last_poll: Option<Instant>,
}

impl Clone for SerialLinks {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl fmt::Debug for SerialLinks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SerialLinks")
            .field("ports", &self.links.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl Circuit {
    /// Open a configured SerialPort component against the host operating system.
    pub fn open_serial_port(&mut self, id: &str) -> Result<()> {
        if self.serial_links.links.contains_key(id) {
            return Ok(());
        }

        let component = self
            .components
            .iter_mut()
            .find(|component| component.id == id)
            .ok_or_else(|| Error::Serial(format!("Serial port component not found: {id}")))?;
        let Kind::SerialPort {
            port_name,
            baud_rate,
            data_bits,
            stop_bits,
            uart,
            ..
        } = &mut component.kind
        else {
            return Err(Error::Serial(format!("{id} is not a SerialPort")));
        };
        if port_name.trim().is_empty() {
            return Err(Error::Serial(format!("{id}: serial port name is empty")));
        }
        let mut link = SerialLink::default();
        link.config.name = port_name.clone();
        link.config.baud_rate = *baud_rate;
        link.config.data_bits = *data_bits as u8;
        link.config.stop_bits = *stop_bits as u8;
        link.open()
            .map_err(|error| Error::Serial(format!("{id}: {error}")))?;
        uart.host_received.clear();
        uart.host_connected = true;
        self.serial_links.links.insert(id.to_owned(), link);
        self.serial_links.last_poll = None;
        Ok(())
    }

    pub fn close_serial_port(&mut self, id: &str) {
        self.serial_links.links.remove(id);
        if let Some(component) = self
            .components
            .iter_mut()
            .find(|component| component.id == id)
        {
            if let Kind::SerialPort { uart, .. } = &mut component.kind {
                uart.host_connected = false;
                uart.host_received.clear();
            }
        }
    }

    pub fn serial_port_is_open(&self, id: &str) -> bool {
        self.serial_links.links.contains_key(id)
    }

    pub(super) fn open_auto_serial_ports(&mut self) -> Result<()> {
        if self.serial_links.auto_opened {
            return Ok(());
        }
        let ids: Vec<_> = self
            .components
            .iter()
            .filter_map(|component| {
                matches!(
                    component.kind,
                    Kind::SerialPort {
                        auto_open: true,
                        ..
                    }
                )
                .then(|| component.id.clone())
            })
            .collect();
        let mut opened: Vec<String> = Vec::new();
        for id in ids {
            let was_open = self.serial_port_is_open(&id);
            if let Err(error) = self.open_serial_port(&id) {
                for opened_id in opened {
                    self.close_serial_port(&opened_id);
                }
                return Err(error);
            }
            if !was_open {
                opened.push(id);
            }
        }
        self.serial_links.auto_opened = true;
        Ok(())
    }

    pub(super) fn poll_serial_ports(&mut self) -> Result<bool> {
        if self.serial_links.links.is_empty() {
            return Ok(false);
        }
        let now = Instant::now();
        if self
            .serial_links
            .last_poll
            .is_some_and(|last| now.duration_since(last) < Duration::from_millis(2))
        {
            return Ok(false);
        }
        self.serial_links.last_poll = Some(now);
        let mut changed = false;
        for (index, component) in self.components.iter_mut().enumerate() {
            let Some(link) = self.serial_links.links.get_mut(&component.id) else {
                continue;
            };
            let Kind::SerialPort {
                baud_rate,
                data_bits,
                stop_bits,
                uart,
                ..
            } = &mut component.kind
            else {
                continue;
            };
            for byte in uart.host_received.drain(..) {
                link.uart_received(byte);
            }
            link.pump()
                .map_err(|error| Error::Serial(format!("{}: {error}", component.id)))?;
            let bytes = std::iter::from_fn(|| link.pop_uart_tx()).collect::<Vec<_>>();
            if !bytes.is_empty() {
                uart.enqueue_host_bytes(bytes);
                let drive = uart.poll_send(
                    &component.id,
                    *baud_rate,
                    *data_bits,
                    *stop_bits,
                    self.circ_time,
                );
                if let Some(at) = drive.arm_at {
                    let target = EventTarget::Device(index);
                    if drive.replace {
                        self.events.cancel(target);
                    }
                    self.events.add(at, target);
                }
                changed |= drive.changed || drive.arm_at.is_some();
            }
        }
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serial;

    #[test]
    fn loopback_host_bridge_transfers_both_directions_and_closes() {
        let _guard = serial::test_lock();
        let mut circuit = Circuit::new();
        circuit
            .add_serial_port("bridge-test-port", "loopback", 9600)
            .add_serial_term("bridge-test-term", 9600)
            .connect("bridge-test-port-tx", "bridge-test-term-rx")
            .connect("bridge-test-term-tx", "bridge-test-port-rx");
        circuit.solve().unwrap();
        serial::remove_session("bridge-test-term:Terminal");
        circuit.open_serial_port("bridge-test-port").unwrap();
        let clone = circuit.clone();
        assert!(!clone.serial_port_is_open("bridge-test-port"));
        let Kind::SerialPort { uart, .. } = &clone.comp("bridge-test-port").unwrap().kind else {
            panic!("expected serial port");
        };
        assert!(!uart.host_connected);
        circuit
            .serial_links
            .links
            .get_mut("bridge-test-port")
            .unwrap()
            .host_write(b"A");
        circuit.run_ps(1_500_000_000).unwrap();
        assert!(serial::out_text("bridge-test-term:Terminal").contains('A'));

        serial::send_text("bridge-test-term:Terminal", "B");
        circuit.run_ps(1_500_000_000).unwrap();
        circuit.serial_links.last_poll = None;
        circuit.poll_serial_ports().unwrap();
        assert_eq!(
            circuit
                .serial_links
                .links
                .get_mut("bridge-test-port")
                .unwrap()
                .host_read(),
            b"B"
        );
        circuit.close_serial_port("bridge-test-port");
        assert!(!circuit.serial_port_is_open("bridge-test-port"));
        serial::remove_session("bridge-test-term:Terminal");
    }

    #[test]
    fn empty_host_port_name_is_reported() {
        let mut circuit = Circuit::new();
        circuit.add_serial_port("empty", "", 9600);
        assert!(
            circuit
                .open_serial_port("empty")
                .unwrap_err()
                .to_string()
                .contains("empty")
        );
    }

    #[test]
    fn auto_open_is_applied_and_rolls_back_if_another_port_fails() {
        let mut circuit = Circuit::from_circ1(
            r#"<circuit version="1.0.0">
<item itemtype="SerialPort" CircId="auto-good" Port="loopback" Auto="true" />
<item itemtype="SerialPort" CircId="auto-bad" Port="" Auto="true" />
</circuit>"#,
        )
        .unwrap();
        circuit.solve().unwrap();
        let error = circuit.run_ps(1).unwrap_err().to_string();
        assert!(error.contains("auto-bad"), "{error}");
        assert!(!circuit.serial_port_is_open("auto-good"));
    }
}
