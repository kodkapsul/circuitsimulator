use std::time::{SystemTime, UNIX_EPOCH};
use std::{env, fs};

use cs_engine::canvas::{Canvas, ImageBuf, Part, Point};
use cs_engine::library::{Library, TYPE_CATEG_MAIN, TYPE_COMPONENT};
use cs_engine::{catalog, subcircuit};

const LED_PKG_CIRC1: &str = r##"<circuit version="1.0.0" rev="0" stepSize="1000000" stepsPS="1000000" NLsteps="100000" reaStep="1000000" animate="1" anicurr="1" ansi="0" width="3200" height="2400" >
<item itemtype="Led" CircId="Led-1" Color="Yellow" Grounded="false" Threshold="2.4 V" MaxCurrent="30 mA" Resistance="600 mΩ" Pos="-124,-36" ShowProp="Color" mainComp="true" />
<item itemtype="Tunnel" CircId="Tunnel-2" Name="anode" IsBus="false" Pos="-156,-36" mainComp="true" />
<item itemtype="Tunnel" CircId="Tunnel-3" Name="cathode" IsBus="false" Pos="-108,-52" mainComp="true" />
<item itemtype="SubPackage" CircId="SubPackage-2" Name="LS" Width="6" Height="5" SubcType="Logic" LogicSymbol="true" CustomColor="false" BckGndColor="#ebf0ff" Border="true" Background="" PackageFile="LS_LS.package" Pins="Pin; type=; xpos=-8; ypos=8; angle=180; length=8; space=0; id=anode; label=an&#xa;Pin; type=; xpos=56; ypos=8; angle=0; length=8; space=0; id=cathode; label=ca&#xa;" Pos="-116,12" ShowProp="SubcType" />
<item itemtype="Connector" CircId="Connector-1" startpinid="Tunnel-2-pin" endpinid="Led-1-lPin" pointList="-156,-36,-140,-36" />
<item itemtype="Connector" CircId="Connector-2" startpinid="Tunnel-3-pin" endpinid="Led-1-rPin" pointList="-108,-52,-100,-52,-100,-36,-108,-36" />
</circuit>"##;

#[test]
fn ordinary_circuit_does_not_shadow_catalog_component() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = env::temp_dir().join(format!(
        "cs-catalog-collision-{}-{unique}",
        std::process::id()
    ));
    let vendor = root.join("vendor");
    fs::create_dir_all(&vendor).unwrap();
    let parent = root.join("Shared.circ1");
    let chip = vendor.join("Shared.circ1");
    fs::write(
        &parent,
        r#"<circuit version="1.0.0"><item itemtype="Resistor" CircId="R-1" /></circuit>"#,
    )
    .unwrap();
    let chip_src = LED_PKG_CIRC1.replace(
        "</circuit>",
        "<item itemtype=\"QemuDevice\" CircId=\"Esp32-1\" mainComp=\"true\" Program=\"/missing-author-firmware.bin\" />\n</circuit>",
    );
    fs::write(&chip, chip_src).unwrap();
    let mut catalog = catalog::Catalog::new();
    catalog.load_xml_str(
        r#"<itemlib><itemset category="Test" type="Subcircuit" folder="vendor"><item name="Shared" /></itemset></itemlib>"#,
        &root.join("vendor.xml"),
    );
    let mut canvas = Canvas::empty();
    canvas.set_catalog(catalog.clone());
    canvas
        .load_circ1(
            &fs::read_to_string(&parent).unwrap(),
            parent.to_str().map(str::to_owned),
        )
        .unwrap();
    assert_eq!(
        subcircuit::resolve_subc("Shared", &canvas.subc_search())
            .unwrap()
            .path
            .as_deref(),
        Some(chip.as_path())
    );
    subcircuit::load_view("Shared-1", "Shared", &canvas.subc_search(), false, None).unwrap();
    for x in [0.0, 80.0] {
        assert!(canvas.scene_add_component_spec("Shared,Subcircuit", Point::new(x, 0.0)));
    }
    let saved = canvas.to_circ1();
    let mut reloaded = Canvas::empty();
    reloaded.set_catalog(catalog);
    reloaded
        .load_circ1(&saved, parent.to_str().map(str::to_owned))
        .unwrap();
    let boards: Vec<_> = reloaded
        .scene()
        .items()
        .iter()
        .filter_map(|item| {
            if let Part::Subcircuit(board) = &item.kind {
                Some((item.id.as_str(), board))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(boards.len(), 2);
    assert_ne!(boards[0].0, boards[1].0);
    for (_, board) in boards {
        assert_eq!(board.nested_path.as_deref(), chip.to_str());
        assert!(!board.package.pins.is_empty());
        assert!(board.program.is_empty());
        assert!(subcircuit::nested_mcu_program(&board.nested_src).is_none());
    }
    let circuit = cs_engine::Circuit::from_circ1_with(&saved, &reloaded.subc_search()).unwrap();
    assert!(
        circuit
            .components()
            .iter()
            .any(|component| component.id.contains("Led-1"))
    );
    let relative_src = LED_PKG_CIRC1.replace(
        "</circuit>",
        "<item itemtype=\"QemuDevice\" CircId=\"Esp32-1\" mainComp=\"true\" Program=\"firmware.bin\" />\n</circuit>",
    );
    fs::write(&chip, relative_src).unwrap();
    let resolved = subcircuit::resolve_subc("Shared", &reloaded.subc_search()).unwrap();
    assert_eq!(
        subcircuit::nested_mcu_program(&resolved.src).as_deref(),
        Some("firmware.bin")
    );
    let firmware = root.join("firmware.bin");
    fs::write(&firmware, b"firmware").unwrap();
    let absolute_src = LED_PKG_CIRC1.replace(
        "</circuit>",
        &format!("<item itemtype=\"QemuDevice\" CircId=\"Esp32-1\" mainComp=\"true\" Program=\"{}\" />\n</circuit>", firmware.display()),
    );
    fs::write(&chip, absolute_src).unwrap();
    let resolved = subcircuit::resolve_subc("Shared", &reloaded.subc_search()).unwrap();
    assert_eq!(
        subcircuit::nested_mcu_program(&resolved.src).as_deref(),
        firmware.to_str()
    );
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn transferred_itemlib_subcircuits_use_the_source_catalog() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = env::temp_dir().join(format!(
        "cs-transfer-itemlib-{}-{unique}",
        std::process::id()
    ));
    let source_dir = root.join("source");
    let target_dir = root.join("target");
    let source_vendor = source_dir.join("vendor");
    let target_vendor = target_dir.join("vendor");
    let project_vendor = root.join("project-vendor");
    fs::create_dir_all(&source_vendor).unwrap();
    fs::create_dir_all(&target_vendor).unwrap();
    fs::create_dir_all(&project_vendor).unwrap();
    let source_chip = source_vendor.join("Shared.circ1");
    let target_chip = target_vendor.join("Shared.circ1");
    let target_direct = target_dir.join("Shared.circ1");
    let project_conflict = root.join("Shared.circ1");
    let project_sibling = root.join("Sibling.circ1");
    let project_itemlib_chip = project_vendor.join("RootOnly.circ1");
    let project_xml = root.join("custom.xml");
    fs::write(&source_chip, LED_PKG_CIRC1.replace("Led-1", "LedSource-1")).unwrap();
    fs::write(&target_chip, LED_PKG_CIRC1.replace("Led-1", "LedTarget-1")).unwrap();
    fs::write(
        &target_direct,
        LED_PKG_CIRC1.replace("Led-1", "LedTarget-1"),
    )
    .unwrap();
    fs::write(&project_conflict, LED_PKG_CIRC1).unwrap();
    fs::write(&project_sibling, LED_PKG_CIRC1).unwrap();
    fs::write(&project_itemlib_chip, LED_PKG_CIRC1).unwrap();
    fs::write(&project_xml, r#"<itemlib><itemset category="Local" type="Subcircuit" folder="project-vendor"><item name="RootOnly" /></itemset></itemlib>"#).unwrap();
    let itemlib = r#"<itemlib>
<itemset category="Local" type="Subcircuit" folder="vendor"><item name="Shared" /></itemset>
<itemset category="Local" type="MCU"><item name="LocalMcu" data="vendor/mcu" /></itemset>
</itemlib>"#;
    let source_mcu = source_vendor.join("mcu.mcu");
    let target_mcu = target_vendor.join("mcu.mcu");
    let project_mcu = root.join("LocalMcu.mcu");
    let mcu = r#"<mcu name="LocalMcu" core="AVR" data="256" prog="64" progword="2" inst_cycle="1" freq="16000000"><datablock name="GPR" start="0" end="31"/></mcu>"#;
    fs::write(&source_mcu, mcu).unwrap();
    fs::write(&target_mcu, mcu).unwrap();
    fs::write(&project_mcu, mcu).unwrap();
    let source_xml = source_dir.join("custom.xml");
    let target_xml = target_dir.join("custom.xml");
    fs::write(&source_xml, itemlib).unwrap();
    fs::write(&target_xml, itemlib).unwrap();
    let source_path = source_dir.join("main.circ1");
    let target_path = target_dir.join("main.circ1");
    let source = "<circuit version=\"1.0.0\">\n<item itemtype=\"Subcircuit\" CircId=\"Shared-1\" Device=\"Shared\" />\n</circuit>";
    let blank = "<circuit version=\"1.0.0\">\n</circuit>";
    fs::write(&source_path, source).unwrap();
    fs::write(&target_path, blank).unwrap();

    let mut origin = Canvas::empty();
    origin.set_catalog(catalog::local_subcircuits(source_path.to_str(), None));
    origin
        .load_circ1(source, source_path.to_str().map(str::to_owned))
        .unwrap();
    origin.select_all();
    let (clip, center) = origin.selection_for_clipboard().unwrap().unwrap();

    let mut target = Canvas::empty();
    target.set_project_dir(target_dir.to_str().map(str::to_owned));
    target.set_catalog(catalog::local_subcircuits(target_path.to_str(), None));
    target
        .load_circ1(blank, target_path.to_str().map(str::to_owned))
        .unwrap();
    let source_search = target.subc_search().with_source_dir(source_dir.to_str());
    let (_, resolved_mcu) = cs_engine::mcu::load_desc_with("LocalMcu", &source_search).unwrap();
    assert_eq!(resolved_mcu.as_deref(), Some(source_mcu.as_path()));
    let mut same_project = target.subc_search();
    same_project.data_dirs.push(root.clone());
    let same_project = same_project.with_source_dir(source_dir.to_str());
    assert_eq!(
        subcircuit::resolve_subc("Shared", &same_project)
            .unwrap()
            .path
            .as_deref(),
        Some(source_chip.as_path())
    );
    assert_eq!(
        subcircuit::resolve_subc("Sibling", &same_project)
            .unwrap()
            .path
            .as_deref(),
        Some(project_sibling.as_path())
    );
    assert_eq!(
        subcircuit::resolve_subc("RootOnly", &same_project)
            .unwrap()
            .path
            .as_deref(),
        Some(project_itemlib_chip.as_path())
    );
    assert_eq!(
        cs_engine::mcu::load_desc_with("LocalMcu", &same_project)
            .unwrap()
            .1
            .as_deref(),
        Some(source_mcu.as_path())
    );
    target
        .paste_from_clipboard(&clip, center, Point::new(80.0, 0.0))
        .unwrap();
    target.import_circuit_path(&source_path).unwrap();
    for item in target.scene().items() {
        let Part::Subcircuit(subc) = &item.kind else {
            panic!("expected subcircuit");
        };
        assert_eq!(subc.nested_path.as_deref(), source_chip.to_str());
    }

    let saved = target.to_circ1();
    let mut reloaded = Canvas::empty();
    reloaded.set_project_dir(target_dir.to_str().map(str::to_owned));
    reloaded.set_catalog(catalog::local_subcircuits(target_path.to_str(), None));
    reloaded
        .load_circ1(&saved, target_path.to_str().map(str::to_owned))
        .unwrap();
    for item in reloaded.scene().items() {
        let Part::Subcircuit(subc) = &item.kind else {
            panic!("expected subcircuit");
        };
        assert_eq!(subc.nested_path.as_deref(), source_chip.to_str());
    }
    let circuit = cs_engine::Circuit::from_circ1_with(&saved, &reloaded.subc_search()).unwrap();
    assert!(circuit.skipped().is_empty(), "{:?}", circuit.skipped());
    assert!(
        circuit
            .components()
            .iter()
            .any(|component| component.id.contains("LedSource-1"))
    );
    assert!(
        !circuit
            .components()
            .iter()
            .any(|component| component.id.contains("LedTarget-1"))
    );

    fs::remove_file(&source_chip).unwrap();
    assert!(subcircuit::resolve_subc("Shared", &same_project).is_none());
    fs::remove_file(&source_mcu).unwrap();
    assert!(cs_engine::mcu::load_desc_with("LocalMcu", &same_project).is_err());
    let search = reloaded.subc_search().with_source_dir(source_dir.to_str());
    assert!(subcircuit::resolve_subc("Shared", &search).is_none());
    let search = reloaded.subc_search();
    assert!(
        search
            .with_source_dir(source_dir.to_str())
            .catalog
            .get("LocalMcu")
            .is_some()
    );
    fs::remove_file(&source_xml).unwrap();
    assert!(
        search
            .with_source_dir(source_dir.to_str())
            .catalog
            .get("LocalMcu")
            .is_some()
    );
    assert!(
        reloaded
            .subc_search()
            .with_source_dir(source_dir.to_str())
            .catalog
            .get("LocalMcu")
            .is_none()
    );
    fs::remove_file(target_chip).unwrap();
    fs::remove_file(target_direct).unwrap();
    fs::remove_file(target_mcu).unwrap();
    fs::remove_file(project_mcu).unwrap();
    fs::remove_file(project_conflict).unwrap();
    fs::remove_file(project_sibling).unwrap();
    fs::remove_file(project_itemlib_chip).unwrap();
    fs::remove_file(project_xml).unwrap();
    fs::remove_file(target_xml).unwrap();
    fs::remove_file(source_path).unwrap();
    fs::remove_file(target_path).unwrap();
    fs::remove_dir(source_vendor).unwrap();
    fs::remove_dir(target_vendor).unwrap();
    fs::remove_dir(project_vendor).unwrap();
    fs::remove_dir(source_dir).unwrap();
    fs::remove_dir(target_dir).unwrap();
    fs::remove_dir(root).unwrap();
}

#[test]
fn local_circ1_subcircuit_loads_in_library_and_canvas() {
    let root = env::temp_dir().join(format!("cs-local-e2e-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("LED_PKG")).unwrap();
    fs::write(root.join("LED_PKG").join("LED_PKG.circ1"), LED_PKG_CIRC1).unwrap();
    let root_circ = root.join("main.circ1");
    fs::write(&root_circ, r#"<circuit version="1.0.0" ></circuit>"#).unwrap();

    // 1. Library surfaces local subcircuits in an expanded Custom category at the top.
    let local = catalog::local_subcircuits(root_circ.to_str(), root.to_str());
    let mut lib = Library::new();
    lib.add_catalog_mcus(&local);
    let rows = lib.visible_rows();
    assert_eq!(rows[0].caption, catalog::LOCAL_SUBCIRCUIT_CATEGORY);
    assert_eq!(rows[0].item_type, TYPE_CATEG_MAIN);
    assert!(rows[0].expanded);
    assert!(rows[0].is_custom);
    assert_eq!(rows[1].caption, "LED_PKG");
    assert_eq!(rows[1].item_type, TYPE_COMPONENT);
    assert_eq!(rows[1].comp_type, "Subcircuit");
    assert!(rows[1].is_custom);

    // 2. Canvas places LED_PKG from an unsaved circuit using project_dir.
    let mut canvas = Canvas::empty();
    canvas.set_project_dir(root.to_str().map(str::to_string));
    canvas.add_component_at("LED_PKG,Subcircuit", Point::new(80.0, 80.0));
    let item = canvas
        .scene()
        .items()
        .iter()
        .find(|i| i.kind.type_name() == "Subcircuit")
        .expect("LED_PKG subcircuit placed via project_dir");
    let Part::Subcircuit(subc) = &item.kind else {
        panic!("expected Subcircuit");
    };
    assert_eq!(subc.device, "LED_PKG");
    assert!(
        subc.logic_symbol,
        "single LS SubPackage should keep logic_symbol=true"
    );
    assert_eq!(subc.package.pins.len(), 2);
    assert_eq!(subc.package.pins[0].id, "anode");
    assert_eq!(subc.package.pins[1].id, "cathode");
    let exposed = subcircuit::exposed_items(&subc.nested_src);
    assert!(exposed.iter().any(|e| e.circ_id == "Led-1"));

    // 3. Reloading a saved circuit in the project root restores LED_PKG cleanly.
    let saved = canvas.to_circ1();
    let mut canvas2 = Canvas::empty();
    canvas2
        .load_circ1(&saved, root_circ.to_str().map(str::to_string))
        .unwrap();
    let reloaded = canvas2
        .scene()
        .items()
        .iter()
        .find(|i| i.kind.type_name() == "Subcircuit")
        .expect("reloaded LED_PKG");
    let Part::Subcircuit(subc2) = &reloaded.kind else {
        panic!("expected Subcircuit");
    };
    assert_eq!(subc2.package.pins.len(), 2);
    assert!(subc2.logic_symbol);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn imported_local_subcircuit_keeps_its_origin_after_reload_and_simulation_build() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = env::temp_dir().join(format!("cs-import-subc-{}-{unique}", std::process::id()));
    let source_dir = root.join("source");
    let target_dir = root.join("target");
    let package_dir = source_dir.join("LED_PKG");
    fs::create_dir_all(&package_dir).unwrap();
    fs::create_dir_all(&target_dir).unwrap();
    let package_path = package_dir.join("LED_PKG.circ1");
    let package_source = LED_PKG_CIRC1.replace("Background=\"\"", "Background=\"background.png\"");
    fs::write(&package_path, package_source).unwrap();
    let background = ImageBuf::filled(1, 1, [12, 34, 56, 255])
        .unwrap()
        .encode_png()
        .unwrap();
    fs::write(package_dir.join("background.png"), background).unwrap();
    let import_path = source_dir.join("source.circ1");
    fs::write(
        &import_path,
        "<circuit version=\"1.0.0\">\n<item itemtype=\"Subcircuit\" CircId=\"LED_PKG-1\" Device=\"LED_PKG\" />\n</circuit>",
    )
    .unwrap();
    let target_path = target_dir.join("target.circ1");
    let mut canvas = Canvas::empty();
    canvas
        .load_circ1(
            "<circuit version=\"1.0.0\">\n</circuit>",
            target_path.to_str().map(str::to_owned),
        )
        .unwrap();
    canvas.import_circuit_path(&import_path).unwrap();
    let saved = canvas.to_circ1();
    let mut reloaded = Canvas::empty();
    reloaded
        .load_circ1(&saved, target_path.to_str().map(str::to_owned))
        .unwrap();
    let Part::Subcircuit(subc) = &reloaded.scene().items()[0].kind else {
        panic!("expected subcircuit");
    };
    assert_eq!(subc.nested_path.as_deref(), package_path.to_str());
    assert_eq!(subc.package.pins.len(), 2);
    assert_eq!(
        subc.background_pixmap.as_ref().unwrap().pixel(0, 0),
        Some([12, 34, 56, 255])
    );
    let search = subcircuit::SubcSearch::from_circuit_path(target_path.to_str());
    let circuit = cs_engine::Circuit::from_circ1_with(&saved, &search).unwrap();
    assert!(circuit.skipped().is_empty(), "{:?}", circuit.skipped());
    assert!(
        circuit
            .components()
            .iter()
            .any(|comp| comp.id.contains("Led-1"))
    );
    fs::remove_file(package_path).unwrap();
    fs::remove_file(package_dir.join("background.png")).unwrap();
    fs::remove_file(import_path).unwrap();
    fs::remove_dir(package_dir).unwrap();
    fs::remove_dir(source_dir).unwrap();
    fs::remove_dir(target_dir).unwrap();
    fs::remove_dir(root).unwrap();
}

#[test]
fn nested_local_circ1_subcircuit_tree_resolves_project_siblings_and_hyphens() {
    let root = env::temp_dir().join(format!("cs-local-nested-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("led-driver")).unwrap();
    fs::create_dir_all(root.join("BoardA")).unwrap();

    fs::write(
        root.join("led-driver").join("led-driver.circ1"),
        LED_PKG_CIRC1,
    )
    .unwrap();

    let board_a_circ1 = r##"<circuit version="1.0.0" rev="0" width="3200" height="2400" >
<item itemtype="Subcircuit" CircId="led-driver-1" Device="led-driver" Pos="0,0" />
<item itemtype="SubPackage" CircId="SubPackage-1" Name="BoardA" Width="6" Height="4" SubcType="Board" LogicSymbol="false" Pins="Pin; type=; xpos=-8; ypos=8; angle=180; length=8; space=0; id=in; label=IN&#xa;" Pos="0,0" />
</circuit>"##;
    fs::write(root.join("BoardA").join("BoardA.circ1"), board_a_circ1).unwrap();

    let main_circ1 = r##"<circuit version="1.0.0" rev="0" width="3200" height="2400" >
<item itemtype="Subcircuit" CircId="BoardA-1" Device="BoardA" Pos="0,0" />
</circuit>"##;
    let main_path = root.join("main.circ1");
    fs::write(&main_path, main_circ1).unwrap();

    let mut canvas = Canvas::empty();
    canvas.set_project_dir(root.to_str().map(str::to_string));
    canvas
        .load_circ1(main_circ1, main_path.to_str().map(str::to_string))
        .unwrap();

    let tree = canvas.snapshot_subcircuits();
    assert_eq!(tree.len(), 1);
    assert_eq!(tree[0].label, "BoardA-1");
    assert!(tree[0].file_path.ends_with("BoardA.circ1"));
    assert_eq!(
        tree[0].children.len(),
        1,
        "nested sibling subcircuit with hyphenated name must appear in hierarchy"
    );
    assert_eq!(tree[0].children[0].label, "led-driver-1");
    assert!(
        tree[0].children[0].file_path.ends_with("led-driver.circ1"),
        "nested sibling subcircuit must resolve file_path from project dir, got: {:?}",
        tree[0].children[0].file_path
    );

    let _ = fs::remove_dir_all(&root);
}
