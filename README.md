# Circuit Simulator

Circuit Simulator is a real-time electronic circuit schematic capture and simulation suite with integrated microcontroller emulation, code editing, and debugging toolchains. Built in Rust and powered by a fluid Qt Quick / QML frontend, it delivers fast, deterministic mixed-signal simulation and embedded systems co-simulation.

![Circuit Simulator](resources/screenshot.png)

## Features

### Mixed-Signal Simulation Engine
- **Non-Linear Analog Solver**: Real-time Modified Nodal Analysis (MNA) solver for continuous-time DC, AC, and transient analysis.
- **Discrete-Event Digital Engine**: Event-driven logic simulation with sub-nanosecond precision and propagation delay modeling.
- **Rich Component Library**:
  - **Passives & Sources**: Resistors, potentiometers, trimmers, capacitors, electrolytic capacitors, inductors, transformers, batteries, DC/AC voltage and current sources, ground, voltage rails, clock and arbitrary waveform generators.
  - **Semiconductors & Actives**: Diodes, Zener diodes, LEDs, RGB LEDs, BJTs (NPN, PNP), MOSFETs (N/P-channel), JFETs, DIACs, TRIACs, SCRs, op-amps, comparators, and linear voltage regulators.
  - **Digital Logic & ICs**: Full logic gate families (AND, NAND, OR, NOR, XOR, XNOR, NOT, Buffers, Tri-State), Flip-Flops (D, JK, T, RS), latches, binary counters, decoders, multiplexers/demultiplexers, shift registers, adders, 555 timers, ADCs, DACs, SRAM, and EEPROM.
  - **Displays & Outputs**: HD44780 LCD, KS0108 Graphic LCD, PCD8544 (Nokia 5110), SSD1306 and SH1107 OLEDs, PCF8833 TFT, 7-segment displays (direct & BCD), LED matrices, LED bars, WS2812 addressable RGB LEDs, DC motors, stepper motors, RC servos, and audio buzzers.
  - **Sensors & Human Interface**: Pushbuttons, toggle & DIP switches, matrix keypads, analog joysticks (KY-023), rotary encoders (KY-040), light-dependent resistors (LDR), thermistors (NTC/PTC), RTDs, strain gauges, DS18B20 1-Wire sensors, DHT22 temp/humidity, DS1307 RTC, DS1621 I2C thermometers, and HC-SR04 ultrasonic sensors.
- **Modular Subcircuits & IC Packaging**: Encapsulate complex circuits into reusable hierarchical blocks with customizable pinouts and visual IC packages (DIP, SOIC, custom).

### Microcontroller Emulation & Co-Simulation
- **Integrated Pure-Rust MCU Cores (`cs-mcu`)**: Cycle-accurate instruction set simulation for:
  - **AVR / Arduino**: ATmega8, ATmega16, ATmega32, ATmega328, ATtiny85, Arduino Uno, Nano, Mega, Leonardo, etc.
  - **PIC**: PIC12 and PIC14 families (PIC12F675, PIC16F628, PIC16F84, PIC16F877, PIC16F88, etc.).
  - **8051 / 8052**: Standard Intel 8051 instruction set and register models.
  - **MCS-6502**: Classic 6502 / 65C02 microprocessor core.
  - **Zilog Z80**: Complete Z80 CPU emulation.
- **Hardware Peripheral Emulation**: Timers, PWM/Capture/Compare (CCP), UART/USART, SPI, TWI/I2C, external interrupts, and EEPROM/Flash data spaces.
- **Scriptable MCUs (`cs-script`)**: Virtual microcontrollers scripted with AngelScript with host bindings for GPIO, UART, SPI, and I2C.
- **QEMU Co-Simulation (`cs-qemu`)**: External QEMU bridge for full 32-bit hardware co-simulation (ESP32 and STM32) communicating via low-latency shared-memory arenas.

### Virtual Instrumentation & Analysis
- **Multi-Channel Oscilloscope**: Real-time waveform display with trigger modes (auto, normal, single), voltage scaling, and timebase controls.
- **Logic Analyzer**: Multi-channel digital timing and state capture.
- **Measurement Tools**: Voltmeter, Ammeter, Frequency Meter, and interactive Signal Probes.
- **Serial Communication**: Serial Monitor and Serial Terminal supporting both host serial ports and virtual MCU streams.
- **Diagnostics & Inspection**: Live MCU register view, pin status monitors, and memory table viewers.
- **Automated Verification**: Integrated `TestUnit` component and batch test runner for automated regression testing.

### Integrated Code Editor & Debugging
- **Multi-Tab Code Editor**: Syntax highlighting, auto-indentation, find/replace, and code formatting.
- **LSP Support**: Language Server Protocol integration for intelligent code completion and diagnostics.
- **Integrated Toolchains**: Compilation support for AVR-GCC, SDCC (8051/PIC/Z80), GPUTILS, Arduino CLI, and AngelScript.
- **Interactive Debugging**: GDB integration with source-level stepping, breakpoints, register watchers, and symbol tables.

### Modern User Interface & Rendering
- **Hardware-Accelerated UI**: Fluid Qt Quick / QML interface with custom grid shaders.
- **Centralized Theme Engine**: Seamless Light and Dark theme support.
- **Native Platform Features**: macOS Touch Bar, native menu bars, title bar customization, and Windows DWM integration.
- **High-Resolution Export**: Export circuit schematics directly to vector SVG, PNG, JPEG, and BMP.
- **Headless CLI**: Run simulations or batch test suites in headless environments (`-nogui`) for CI/CD pipelines.

---

## Architecture

The project is structured as a Rust workspace with modular crates:

```
CircuitSimulator/
├── crates/
│   ├── cs-app/       # Qt Quick / QML application shell, native windowing, canvas items
│   ├── cs-egui/      # Qt-free egui/wgpu application shell
│   ├── cs-engine/    # MNA solver, digital event engine, component catalog, canvas rendering, CLI
│   ├── cs-mcu/       # Pure-Rust MCU cores (AVR, PIC, 8051, 6502, Z80) and hardware peripherals
│   ├── cs-qemu/      # QEMU co-simulation bridge and shared-memory arena for ESP32/STM32
│   └── cs-script/    # Embedded AngelScript engine binding
├── qml/              # Qt Quick QML components, views, dialogs, and styling
├── resources/        # Shaders, icons, fonts, translations, MCU definitions, and assets
└── scripts/          # Build and packaging scripts (macOS app bundler, translations)
```

For the Turkish architecture guide, module responsibilities, and data flows,
see [ARCHITECTURE.md](ARCHITECTURE.md).

---

## Building

### Prerequisites

- **Rust Toolchain**: Rust 2024 edition (Rust 1.85 or later) — [rustup.rs](https://rustup.rs)
- **Qt 6**: Qt 6.9+ (CI builds with Qt 6.10.3) Core, Gui, Quick, Qml development packages along with `qtshadertools` (`moc`, `rcc`, `qsb`, `qmake`). On Linux, if building against distribution Qt packages rather than the Qt installer, also install private headers and shader baker (e.g., `qt6-base-private-dev` and `qt6-shader-baker` on Debian/Ubuntu)
- **C++ Compiler**: A C++17 compatible compiler (Clang, GCC, or MSVC)
- **Host Dependencies (Linux)**: `pkg-config`, `libasound2-dev` (ALSA), `libudev-dev`, `libvulkan-dev`

### Build Instructions

```sh
# Clone the repository
git clone https://github.com/velitasali/CircuitSimulator.git
cd CircuitSimulator

# Build the application in release mode
cargo build -p cs-app --release

# Run the application
cargo run -p cs-app --release
```

### Linux AppImage & Debian Package

To build a standalone Linux AppImage and `.deb` package (requires `linuxdeploy` / `linuxdeploy-plugin-qt` / `appimagetool` on `PATH` for the AppImage, and `dpkg-deb` for the `.deb`):

```sh
cargo build -p cs-app --release
QT_ROOT="$HOME/Qt/6.10.3/gcc_64" ./scripts/linux/package.sh release
```

Outputs are written to `dist/linux/`.

### macOS Application Bundle

To build a standalone macOS `.app` bundle:

```sh
./scripts/macos/bundle.sh release
```

The output bundle will be generated at `target/release/Circuit Simulator.app`.

### Windows Installer & Bundle

To build a standalone Windows staging directory and Inno Setup installer:

```powershell
# Build and package with Inno Setup (requires Qt 6 and Inno Setup 6)
pwsh scripts/windows/package.ps1 -Configuration release -BuildInstaller
```

The installer executable will be generated at `dist/CircuitSimulator-setup.exe`.

### Running Tests

```sh
cargo test --workspace
```

The engine enables native audio and serial-port access by default. Hosts can
build without these native backends while retaining simulated serial and
audio sample generation:

```sh
cargo build -p cs-engine --no-default-features
```

To disable only one backend, use `--no-default-features --features native-audio`
or `--no-default-features --features native-serial`. Without native audio,
hosts can supply their own `AudioSink`; without native serial, opening a real
port returns an error.

`VelloGpu::from_device` also lets a host supply its own compatible wgpu device
and queue instead of using the engine's process-wide GPU context.
The memory table's typed row and cell-edit helpers are available in
`cs_engine::memdata` without depending on Qt or its JSON presentation.

---

## Command Line Usage

Circuit Simulator can be launched interactively or in headless mode:

```sh
# Launch GUI and open a circuit file
circuitsimulator path/to/circuit.circ1

# Launch GUI without restoring the previous project session
circuitsimulator -noproject

# Run a circuit headlessly until interrupted
circuitsimulator -nogui -runcirc path/to/circuit.circ1

# Run automated batch tests across a directory of circuits
circuitsimulator -nogui -test path/to/circuits/

# Display help and usage information
circuitsimulator --help
```

For a separate command-line executable that does not require Qt, build and run:

```sh
cargo build -p cs-engine --bin circuitsimulator-cli
cargo run -p cs-engine --bin circuitsimulator-cli -- -runcirc path/to/circuit.sim1
cargo run -p cs-engine --bin circuitsimulator-cli -- -test path/to/circuits/
```

The circuit runs until interrupted. Batch mode reports TestUnit results and
returns a nonzero exit code on failure; circuits without a TestUnit are skipped.
The engine's other native dependencies, including AngelScript and QEMU
integration, are not removed by this executable.
Use `--no-default-features` when building to omit native audio and serial access.

### Experimental Qt-free viewer

The separate `cs-egui` prototype opens a circuit view:

```sh
cargo run -p cs-egui -- path/to/circuit.sim1
```

The entry point and shared application state are in `crates/cs-egui/src/main.rs`;
document lifecycle, frame orchestration, canvas input/rendering and the
simulation worker are organized in separate modules. See
[ARCHITECTURE.md](ARCHITECTURE.md) for the module map and data flow.

Starting without a file opens an empty, untitled circuit ready for editing and
simulation. Use Open to choose a circuit with the native file picker, or drop
a circuit file onto the window. Failed loads leave the current circuit unchanged.
The File, Edit, View and Simulation menus provide access to the available
operations; the toolbar remains available for common actions.
File > Settings edits application defaults and canvas display preferences.
Apply saves them to the shared application settings file; changes to circuit
and simulation defaults affect new circuits, not the current circuit. Grid and
component-rectangle visibility apply immediately, including during simulation.
Frame rate and slope steps take effect at the next simulation start. Reset
supported settings changes only the controls in this panel and must be applied.
The interface identifies settings it does not yet support; editor settings,
theme and font selection, update checks, and canvas scrollbars are unavailable.
Language changes affect translated UI strings; some interface text remains English.
Open Circuit Settings from the toolbar or Simulation menu to change the canvas
size, animations, symbols, simulation speed, reactive step and nonlinear iteration
limit. Changes are undoable and saved in the circuit file. Settings can be edited
only while simulation is stopped; each setting can be restored to the app default.
The Simulation menu also toggles logic and current-flow animation while running
or paused. These settings are saved with the circuit and can be undone after
the simulation stops.
During simulation the Simulation Time card shows timing, speed, load, tick FPS and
the active MCU. Close it or use the Simulation Info toolbar button to toggle it;
its current-flow animation slider also works while paused. GUI load measures time
spent in the viewer's update function, excluding asynchronous GPU execution.
Use Simulation → AC Sweep to analyze a copy of the editor circuit with multiple
probe pins and an optional reference. The magnitude and phase plots support
cursor measurements, zooming and CSV/PNG export. While a simulation is running,
the sweep uses the editor circuit, not the live simulation state.
Simulation → DC Parameter Sweep / Curve Tracer sweeps a source or passive
parameter, optionally stepping a second parameter to produce curve families.
It supports multiple probes, differential voltage, current/voltage/power axes,
logarithmic scales, cursors, zoom and CSV/PNG export. It likewise analyzes the
editor circuit rather than a running simulation. The DC solver may repeat the
last converged operating point when subsequent steps fail to converge; those
points are not distinguished in the result. The solver adjusts the requested
step to include both endpoints.

ESP32 co-simulation requires the patched QEMU with the `esp32-cs` machine and
ESP32 ROM files; a standard or older SimulIDE QEMU is not interchangeable.
Place the emulator and its runtime libraries in `data/qemu-cosim/bin` beside
the application, and the ROM files in `data/bin/esp32/rom/bin`.
`CS_QEMU_DIR` takes precedence when selecting an emulator.

It uses the same wgpu device for Vello and egui and displays the GPU texture
without a CPU readback. Use the wheel to pan vertically, Ctrl/Cmd+wheel to zoom at
the pointer, or drag with the middle mouse button to pan in both directions.
Horizontal wheel and touchpad scrolling do not pan the canvas. Zoom buttons are also
available. Run, Pause, Resume and Stop control a simulation on a separate
thread from the bottom status bar; the bar also shows the cursor's circuit
coordinates. A fixed-size cross marks circuit origin (0, 0) on the canvas.
The scene is updated as the simulation advances. The displayed average
speed is simulated time divided by active wall-clock time since the session
started (including initialization but excluding pauses); 100% means real time.
The average appears after 500 ms of active time, and the target comes from the
circuit settings.
Controls remain interactive while paused, but their electrical changes are
solved only on resume. A button pressed and released during a pause therefore
does not generate a deferred pulse; a control still held on resume takes effect.
During simulation,
left-click pushbuttons and switches to operate them; a pushbutton stays pressed
until released. Drag-supported controls, such as the KY-023 joystick and touchpad,
can also be operated. While the simulation is running or paused, Shift+wheel
adjusts a control under the pointer without panning; Ctrl/Cmd+wheel still zooms.
Click the canvas to focus keyboard shortcuts for keypads and components with
assigned keys; changing focus releases held keys. Keys that egui does not report
as key events (such as the numeric keypad's multiply key) and IME text input are
not supported as component shortcuts. When stopped, click a component or wire
to select it, then use Delete/Backspace or the Delete button to remove it.
Drag from empty canvas space to select a rectangular region. Components and
wires intersecting the rectangle are selected. Drag a selected component body
or selected wire to move the group, or press Delete to remove it. Attached wires
remain connected during moves; deleting components also removes their attached
wires. Right-clicking a selected group preserves its selection.
Right-click a component for copy, cut, remove, properties, rotation and mirror
commands. Ctrl+C/X copies or cuts the selection to the system clipboard, and
Ctrl+V pastes it at the canvas pointer, including between application instances.
For RAM, ROM, dynamic RAM and I2C memory components, the context menu also
provides a memory table and data import/export. Select a byte in the table and
apply a hexadecimal value while stopped; edits and imports are undoable and
saved with the circuit. Import accepts decimal `.data`, Intel HEX (`.hex` or
`.ihx`; data, EOF and extended linear address records) and binary files;
export writes `.data` or `.bin` to a new file without overwriting an existing
one. The table displays live memory while running or
paused, but editing and import are disabled. Export during simulation reads
the current live memory. Runtime memory changes are discarded on stop unless
exported separately.
Right-click an SD Card Reader to select an existing disk image or eject it.
These actions are undoable and available only while simulation is stopped.
The image is loaded entirely into memory, and simulated writes modify the
image file directly and cannot be undone. Writes beyond its capacity are
rejected. Unreadable images and failed writes are reported in the simulation
console; keep a backup before using an image.
Right-click a Wave Generator to load a WAV audio file. The file remains an
external reference, so keep it at the same path when reopening the circuit.
Right-click an Image component to load a PNG, JPEG or BMP image, or save the
displayed image as PNG. Enable the image's Embed background property to store
its data in the circuit; otherwise the original image remains an external
reference. Loading audio or images is undoable and requires the simulation to
be stopped. Saving an image is also available while running or paused and
creates a new file without overwriting an existing one.
Right-click a SubPackage and choose Generate Pins to add or replace pins on
each side. Generation is available only while simulation is stopped and can be
undone, including wires removed when their pins no longer exist. When appending,
choose a prefix, start index and sides that do not duplicate existing pin IDs or
positions. Appending cannot resize the package if that would detach existing
pins from its boundary.
The Footprints submenu provides DIP-8, 14, 16, 20, 24, 28 and 40, plus a
four-input, two-output logic symbol. Choosing one replaces the package after
confirmation. Wires on retained pin IDs move with their pins; wires on removed
pins are removed. The operation is undoable and requires simulation to stop.
Right-click a SubPackage pin and choose Edit Pin to change its ID, label, type
or geometry, or to delete it. Renaming or deleting a pin removes its attached
wires; undo restores them. Pin editing is disabled while simulation is running
or paused.
SubPackage context menus also load and export `.package` files. Loading replaces
the current package and may remove wires attached to missing pins; the change
can be undone. Export creates a new file without overwriting an existing one.
Relative background images are exported as absolute references; keep those
files available at that path. Embedded `bckgnddata` images are preserved in
the circuit and exported package; invalid embedded images are rejected.
Choose Select Exposed Components from a SubPackage's context menu, then click
components to toggle which properties are exposed when the circuit is used as
a subcircuit. Click empty space, right-click, press Esc, or choose Done to finish.
Each toggle can be undone and is available only while simulation is stopped.
Choose Edit Board Layout from a SubPackage's context menu to arrange components
on its board. Drag components onto or off the board, rotate them with R or the
Rotate button, and use the mirror buttons to flip them. Choose Done or press Esc
to return to the schematic; Undo and Redo remain available in the toolbar.
Entering this mode converts a non-board package to a Board, which can be undone.
Editing and simulation are disabled while the board layout is open, and board
editing is available only when simulation is stopped. Board placement is stored
once per component, shared by all SubPackages in the circuit; it does not support
independent layouts for multiple packages.
Right-click a supported digital pin and choose Invert Pin to toggle its logic
polarity. The menu shows its current state; the edit is undoable, survives
copy/paste and saving, and requires simulation to be stopped. Pin inversion
symbols on component bodies do not yet reflect every per-pin override.
Copied components retain their original resource directory as an absolute path.
Right-click empty canvas space for Paste, Undo (Ctrl+Z), Redo (Ctrl+Y), and
Import Circuit. Import overlays a `.circ1`, `.sim1`, or `.sim2` file at its
original coordinates and can be undone in one step. Choose the file using the
native picker; unsupported components and invalid files are reported without changing
the current circuit. Import is disabled while simulation is running or paused.
Imported components retain their original resource directory as an absolute path
in the saved circuit. Keep those resources at that location when moving or
sharing the saved circuit. For transferred components, local XML item libraries
are resolved from that source directory rather than the destination project.
Choose Save Circuit as Image from the File menu or the empty-canvas context
menu. PNG, JPEG and BMP export the current viewport; SVG exports the drawing
area as vectors. Include the desired extension in the file name. Image export
is available while stopped.
Menu Paste uses the application's copied selection and places it at the
right-click position.
Copying and cutting individual wires are not supported. Right-click a wire to
remove it.
Ctrl+E opens properties; Ctrl+R and Ctrl+Shift+R rotate clockwise and
counterclockwise; Ctrl+L mirrors across the vertical axis and Ctrl+Shift+L across
the horizontal axis.
Deleting a component also removes its attached wires. Drag a component body to
move it; attached wires remain connected. A control may activate on press and
is released when the drag begins. Wire segments and corners can also be dragged
while their ends remain connected; the cursor indicates the drag direction.
To draw a wire, click a pin or junction, click empty space to add corners, then
click a pin, junction or existing wire to connect. Hold Shift for diagonal
routing; press Escape to cancel. An orthogonal routing click fixes the last
segment's axis, not both coordinates of the corner: the corner can still slide
along that segment until the next turn is confirmed. Diagonal clicks fix their
endpoint. Shift-click or Shift-drag a junction to select
or move it instead of drawing. Wires cannot start directly from another wire.
Undo restores moves, deletions and completed wires. The Components sidebar uses
the standard component catalog and its bundled icons; search by name or expand
categories, then
drag a component onto the canvas or click it and click the canvas to place it.
After a circuit is saved or opened, the sidebar also lists local subcircuits
and item libraries found beside it and in its `data` directory. Use Refresh
local components after adding or removing files. An untitled circuit discovers
these components after its first save. Refresh checks for catalog changes that
would redirect a placed top-level subcircuit or MCU.
The symbol follows the pointer. In click-to-place mode, R rotates it and each
canvas click places another copy; Escape or right-click on the canvas cancels.
Dragging places one copy on release. Each placement snaps to the circuit grid
and supports Undo/Redo. Missing component resources are reported in the sidebar.
Components, wires and their properties cannot be edited while running or paused.
Live controls only change the simulation's runtime state. When stopped,
double-click a component to edit its available properties in a child window.
The Show checkboxes control the component label and the one property value
displayed on the canvas. Drag either label to reposition it without moving
the component.
Text edits require Enter or Apply; changes are used by the next simulation.
Undo and Redo are available while stopped. Save writes the current `.circ1` or
`.sim1` file only if it has not changed on disk; Save As opens the native file
picker and creates a new file in the same directory to preserve relative file
references. An untitled circuit's first save can be in any directory; relative
file references are resolved from that directory after saving. File > New Circuit
starts a new blank circuit. Unsaved changes are confirmed before creating or
opening another circuit or closing the application; simulation is stopped first.
The file shortcuts are Ctrl+N, Ctrl+O, Ctrl+S and Ctrl+Shift+S; they are inactive
while a text field has keyboard focus or a blocking dialog is open.
Save writes in place, so a failed write may leave a partially written file.
The properties window closes when simulation starts; no component-property
hover popup is shown. For a subcircuit, the window also shows editable
properties of components marked as exposed in its source circuit. Changes are
stored per instance and support Undo/Redo. The primary nested MCU's firmware is
edited once in the subcircuit's Main section; its other exposed properties and
other MCUs' firmware fields remain available. Exposed property values currently
cannot contain `<`, double quotes or line breaks.

When stopped, right-click a single top-level MCU for Load Firmware, Reload
Firmware, Load EEPROM data from file, or Save EEPROM data to file. Use the
native file picker to select the file; load and save commands open it directly.
Reload Firmware uses the MCU's existing firmware path.
In the MCU properties window, the file icon beside Program File selects and
applies a firmware path; typing a path still requires Enter or Apply.
EEPROM imports support `.data`, Intel HEX and binary files. Exports create new
`.data` or `.bin` files and never overwrite an existing file. Imports and firmware
changes support Undo/Redo and target only the clicked MCU. EEPROM is included in
the circuit file only when that MCU's Save EEPROM option is enabled. These menu
actions are not yet available for MCUs inside subcircuits or QEMU devices.
Main MCU selects the default device for this open circuit; the first top-level
MCU is used until one is selected. This choice survives simulation stop/start
but is reset when a circuit is opened and is not saved in the circuit file.
Open MCU monitor inspects the clicked MCU without changing the Main MCU.
It is also available while running or paused; file operations and Main MCU
changes remain disabled then.

Open Monitor lists that MCU's actual USART, TWI and SPI modules (for example
USART0, TWI and SPI). Each port has its own window with TX (sent by MCU) and
RX (received by MCU) logs. These use the shared Rust serial-monitor pipeline,
including completed SPI transfers in master and slave mode; aborted partial
SPI bytes are not logged. The windows are currently available for top-level
MCUs, not nested MCUs or QEMU devices.
USART windows can send UTF-8 text with optional CR, or one decimal byte
(0-255), to that specific port while simulation is running and unpaused.
TWI and SPI windows are read-only bus monitors. ASCII, HEX, DEC, OCT and BIN
display modes affect subsequently captured bytes, not existing log text.
Clear removes the port's logs. Pause capture discards new log bytes without
pausing the simulation; closing a window resumes capture. Each direction's
log is bounded to about 100 KB by the shared serial logger.
Stopping preserves logs for inspection. Starting a new run clears the circuit's
logs and pending sends, and resumes capture; display mode and CR preferences
are retained for windows that remain open. Opening another circuit closes
the peripheral windows and discards their sessions.

For Serial Terminal and Serial Port, click the component's Open button or
right-click it and choose Open Serial Monitor. ESP-01 also offers the monitor
from its context menu. Terminal text defaults to a CRLF line ending; choose
another ending when needed. Each component has its own sent and received logs.
The ESP-01 monitor is read-only: connect a terminal to its UART pins to send AT
commands. ESP-01 networking is simulated, not a real Wi-Fi connection.

Serial Port can bridge its circuit pins to a host COM/TTY device. Set Port Name,
baud rate, data bits and stop bits in its properties, start the simulation, and
use Open host port in its monitor. Auto Open opens the configured port on
simulation start; stopping releases it. Host ports support 5–8 data bits. Builds
without the `native-serial` feature report an error when opening a host device.
The same Auto Open setting is available to the headless engine.

The Console button shows or hides the simulation log. It displays the latest
1,000 entries from the shared simulation logger, with a Clear button; messages
continue to be written to the terminal.

The MCU monitor toolbar button opens a read-only view of the Main MCU's
status bits, program counter, named registers, RAM, flash and EEPROM. The PC
can be displayed in program words or bytes; Flash can follow the PC. It
refreshes while open, including when paused. Memory and registers are not
available for every device (such as QEMU). Use the Registers tab to add or
remove named registers in the Watch tab. Watches are kept while stopping and
restarting the same circuit, but are cleared when a circuit is opened and are
not saved between application sessions. Switching to another MCU clears the
watches and register filter so addresses from different devices are not mixed.
The toolbar reopens the Main MCU view; the context menu can target a different
MCU in the same window. Monitor data is read from the simulation worker, not
the editor's inactive MCU. Arbitrary expressions and source
variables are not yet supported.

The simulation runs from the loaded circuit's source in a separate canvas.
On stop, EEPROM from top-level MCUs with Save EEPROM enabled is retained in
the circuit; Save or Save As writes it to the file. Opening another circuit
or closing the window stops simulation first and prompts for unsaved changes.
Other runtime state is discarded. Running a circuit may still change external
files or use external devices; use copies when needed.

Right-click an oscilloscope or logic analyzer and choose its window to view live
captures while the simulation is running or paused. The oscilloscope displays
four channels with time and voltage scaling, trigger, filtering, auto scale and
a spectrum peak; the logic analyzer displays eight channels with time,
threshold and trigger controls and can export VCD while the simulation is active.
Hover a trace to inspect its value. The last capture remains visible after
stopping; a new run clears it. These expanded views currently require exactly
one instrument of each type in the running circuit, including subcircuits; if
there are multiple, the view reports the limitation instead of displaying another
device's data. Their window settings are session controls, not saved circuit
properties. Protocol decoding and the Qt scope's second cursor are not yet
available in these windows.

This prototype does not replace the Qt app and has not been benchmarked against it.

For MCU sleep/wake diagnostics, set `CS_TRACE_MCU_SLEEP=1` before launching.
Transitions and the interrupt vector appear in the simulation console and in
the terminal. Diagnostics remain disabled by default.

AVR power-down sleep freezes the modeled synchronous timers and serial clocks;
low-level external interrupts, pin-change interrupts and watchdog interrupts
can wake it. Other AVR sleep modes and wake sources are not fully modeled.

### Simulation tick benchmark

Measure the engine's existing canvas simulation tick without Qt or rendering:

```sh
cargo run --release -p cs-engine --example bench_canvas -- path/to/circuit.sim1 200 5
```

The optional numbers are measured and warmup ticks. The report includes tick
latency percentiles and simulated time per wall second with ticks run back to
back. This is not a GUI FPS or Qt-versus-egui comparison. Record the circuit,
settings, build, machine and workload when comparing runs. The engine's stop
summary includes warmup; the benchmark measurements exclude it.
The report also counts ticks above the configured frame interval and the
engine's internal solver budget. These are tick wall times, not proof that
the solver itself used its full budget or that a GUI frame was missed.

The benchmark runs the circuit, including MCU/QEMU and host I/O where configured.
Use disposable circuit and data copies if external devices or writable files
must not be affected.

For static full-frame Vello rendering without a window or simulation:

```sh
cargo run --release -p cs-engine --example bench_render -- path/to/circuit.sim1 100 5
```

The optional arguments are measured and warmup frames. It reports CPU scene
recording, submission, and wall time through GPU completion at 1280x720, DPR 1.
Frames are serialized; completion includes scheduling and polling overhead,
not GPU timestamps. It excludes GUI presentation, partial redraw, and simulation,
so it cannot by itself compare Qt and egui or predict interactive FPS.

---

## License

Circuit Simulator is open-source software distributed under the terms of the GNU General Public License v3 (GPL-3.0-or-later). See [`COPYING`](COPYING) for details.
