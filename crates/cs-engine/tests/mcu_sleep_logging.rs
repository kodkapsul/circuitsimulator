use cs_engine::logging;
use cs_engine::mcu::McuComp;
use cs_mcu::{Device, McuState};

const AVR: &str = r#"
<mcu name="trace-avr" core="AVR" data="512" prog="256" progword="2" inst_cycle="1" freq="16000000">
  <regblock start="0" end="0xFF" streg="SREG">
    <register name="PINB" addr="0x23" reset="0"/>
    <register name="DDRB" addr="0x24" reset="0"/>
    <register name="PORTB" addr="0x25" reset="0"/>
    <register name="EICRA" addr="0x69" reset="0" bits="ISC00,ISC01"/>
    <register name="EIMSK" addr="0x3D" reset="0" bits="INT0"/>
    <register name="EIFR" addr="0x3C" reset="0" bits="INTF0"/>
    <register name="SMCR" addr="0x53" reset="0" bits="SE,SM0,SM1,SM2"/>
    <register name="SPL" addr="0x5D" reset="0"/>
    <register name="SPH" addr="0x5E" reset="0"/>
    <register name="SREG" addr="0x5F" reset="0" bits="C,Z,N,V,S,H,T,I"/>
  </regblock>
  <stack spreg="SPL,SPH" increment="post-dec"/>
  <port name="PORTB" pins="8" outreg="PORTB" dirreg="DDRB" inreg="PINB">
    <extint name="INT0" pin="PORTB2" configbits="ISC00,ISC01"/>
  </port>
  <interrupts enable="I">
    <interrupt name="INT0" enable="INT0" flag="INTF0" vector="0x0002" clear="1"/>
  </interrupts>
  <sleep name="SLEEP" configregsA="SMCR"/>
</mcu>
"#;

fn sleep_and_wake(device: &mut Device) {
    device.reset();
    device.start();
    device.load_words(&[0x9588, 0xCFFF]);
    device.set_pin_input("trace-1-PORTB2", true);
    device.poke_reg(0x53, 5);
    device.poke_reg(0x69, 0);
    device.poke_reg(0x3D, 1);
    device.poke_reg(0x5F, 0x80);
    device.step_cpu();
    assert_eq!(device.state, McuState::Sleeping);
    device.set_pin_input("trace-1-PORTB2", false);
    device.advance();
    assert_eq!(device.state, McuState::Running);
}

#[test]
fn sleep_diagnostics_reach_simulation_log_only_when_enabled() {
    let device = Device::from_xml("trace-1", AVR).unwrap();
    let mut mcu = McuComp::from_device(device);

    logging::clear_simulation();
    mcu.device.set_sleep_trace_enabled(false);
    sleep_and_wake(&mut mcu.device);
    assert!(logging::drain_simulation().is_empty());

    mcu.device.set_sleep_trace_enabled(true);
    sleep_and_wake(&mut mcu.device);
    let entries = logging::drain_simulation();
    assert_eq!(entries.len(), 2);
    assert!(entries[0].contains("MCU trace-1: sleep, next_pc="));
    assert!(entries[0].contains("sleep_config=0x05"));
    assert!(entries[1].contains("MCU trace-1: wake interrupt INT0, vector=0x2"));
}
