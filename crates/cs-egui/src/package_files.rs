use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{self, Path};

use cs_engine::canvas::Canvas;
use cs_engine::canvas::scene::Part;
use cs_engine::components::shape;
use cs_engine::components::{ComponentChange, SubPackage};
use cs_engine::package;

fn validate_embedded_background(data: &str) -> Result<(), String> {
    if data.is_empty() {
        return Ok(());
    }
    if data.len() < 16 || data.len() % 2 != 0 || !data.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Embedded package background must contain hexadecimal image data.".into());
    }
    if shape::decode_image_bytes(&shape::hex_to_bytes(data)).is_none() {
        return Err("Cannot decode embedded package background image.".into());
    }
    Ok(())
}

pub fn load(
    canvas: &mut Canvas,
    uid: &str,
    path: &Path,
    simulation_active: bool,
) -> Result<bool, String> {
    if simulation_active || canvas.sim_running() {
        return Err("Stop the simulation before loading a package.".into());
    }
    if !matches!(
        canvas.scene().item_by_id(uid).map(|item| &item.kind),
        Some(Part::SubPackage(_))
    ) {
        return Err(format!("Package '{uid}' no longer exists."));
    }
    let path = path::absolute(path)
        .map_err(|error| format!("Cannot resolve {}: {error}", path.display()))?;
    let path_text = path
        .to_str()
        .ok_or("Package path is not valid Unicode.")?
        .to_owned();
    if path_text
        .chars()
        .any(|c| matches!(c, '&' | '<' | '>' | '"' | '\n' | '\r'))
    {
        return Err(
            "The package path contains characters that cannot be saved safely in a circuit.".into(),
        );
    }
    let xml = fs::read_to_string(&path)
        .map_err(|error| format!("Cannot read package {}: {error}", path.display()))?;
    let mut package = package::parse_package_xml(&xml)
        .map_err(|error| format!("Invalid package {}: {error}", path.display()))?;
    validate_embedded_background(&package.bckgnd_data)?;
    package.package_file = path_text;
    let parent = path.parent().map(Path::to_path_buf);
    let mut loaded = SubPackage::new(package);
    if (!loaded.package.background.is_empty() || !loaded.package.bckgnd_data.is_empty())
        && !loaded.resolve_background(parent.as_deref())
    {
        return Err(format!(
            "Cannot load package background '{}'.",
            loaded.package.background
        ));
    }
    let change = canvas.apply_component_edit(ComponentChange::structural(uid), move |scene| {
        let Some(item) = scene.item_by_id_mut(uid) else {
            return false;
        };
        let Part::SubPackage(subpackage) = &mut item.kind else {
            return false;
        };
        *subpackage = loaded;
        true
    });
    if !change.history {
        return Err(format!("Cannot update package '{uid}'."));
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use std::env;
    use std::path::PathBuf;
    use std::process;
    use std::time::{SystemTime, UNIX_EPOCH};

    use cs_engine::canvas::ImageBuf;
    use cs_engine::subcircuit::SubcSearch;

    use super::*;

    fn test_directory() -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = env::temp_dir().join(format!("cs-package-{}-{unique}", process::id()));
        fs::create_dir(&path).unwrap();
        path
    }

    #[test]
    fn package_import_export_roundtrip_and_undo_connections() {
        let dir = test_directory();
        let input = dir.join("input.package");
        let output = dir.join("output.package");
        fs::write(
            &input,
            r#"<packageB name="New" width="4" height="5" background="" type="None">
    <pin type="inv" xpos="-8" ypos="8" angle="180" length="8" id="in" label="Input"/>
    </packageB>"#,
        )
        .unwrap();
        let mut canvas = Canvas::empty();
        let uid = canvas.scene_mut().add_subpackage(0.0, 0.0);
        canvas.generate_package_pins(&uid, 1, 0, 0, 0, "old", 1, true);
        let resistor = canvas.scene_mut().add_default_resistor(-80.0, 8.0);
        let from = format!("{uid}-old1");
        let to = format!("{resistor}-rPin");
        let from_pos = canvas.scene().pin_scene(&from).unwrap();
        let to_pos = canvas.scene().pin_scene(&to).unwrap();
        canvas
            .scene_mut()
            .connect_pins(&from, from_pos, &to, to_pos);
        canvas.mark_saved();
        assert!(load(&mut canvas, &uid, &input, true).is_err());
        assert!(!canvas.is_modified());
        assert!(load(&mut canvas, &uid, &input, false).unwrap());
        assert!(canvas.scene().wires().is_empty());
        let pin = canvas.get_package_pin(&uid, "in").unwrap();
        let source = canvas.to_circ1();
        let mut reopened = Canvas::empty();
        reopened.load_circ1(&source, None).unwrap();
        assert_eq!(reopened.get_package_pin(&uid, "in"), Some(pin.clone()));
        save(&canvas, &uid, &output).unwrap();
        let saved = fs::read(&output).unwrap();
        assert!(save(&canvas, &uid, &output).is_err());
        assert_eq!(fs::read(&output).unwrap(), saved);
        let mut second = Canvas::empty();
        let target = second.scene_mut().add_subpackage(0.0, 0.0);
        load(&mut second, &target, &output, false).unwrap();
        assert_eq!(second.get_package_pin(&target, "in"), Some(pin));
        canvas.undo();
        assert_eq!(canvas.scene().wires().len(), 1);
        assert!(canvas.get_package_pin(&uid, "old1").is_some());
        canvas.redo();
        assert!(canvas.scene().wires().is_empty());
        fs::remove_file(input).unwrap();
        fs::remove_file(output).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn invalid_import_preserves_undo_redo_and_rejects_bad_exports() {
        let dir = test_directory();
        let input = dir.join("bad.package");
        let mut canvas = Canvas::empty();
        let uid = canvas.scene_mut().add_subpackage(0.0, 0.0);
        canvas.generate_package_pins(&uid, 1, 0, 0, 0, "old", 1, true);
        canvas.undo();
        let before = canvas.to_circ1();
        for invalid in [
            "not xml",
            r#"<packageB width="bad"></packageB>"#,
            r#"<packageB><pin id="x"/><pin id="x"/></packageB>"#,
            r#"<packageB><pin id="x"></packageB>"#,
            r#"<packageB><pin id="x" xpos="bad"/></packageB>"#,
            r#"<packageB><pin id="x" label="a&amp;b"/></packageB>"#,
            r#"<packageB border="maybe"/>"#,
            r#"<packageB bckgnddata="ffee"/>"#,
            r#"<packageB bckgnddata="89504e470d0a1a0g"/>"#,
            r#"<packageB bckgnddata="89504e470d0a1a0"/>"#,
            r#"<packageB bckgnddata="89504e470d0a1a0a"/>"#,
            r#"<packageB background="missing.png"/>"#,
        ] {
            fs::write(&input, invalid).unwrap();
            assert!(load(&mut canvas, &uid, &input, false).is_err(), "{invalid}");
            assert_eq!(canvas.to_circ1(), before);
            assert!(canvas.can_redo());
        }
        assert!(load(&mut canvas, "missing", &input, false).is_err());
        assert!(save(&canvas, &uid, &dir.join("wrong.txt")).is_err());
        fs::remove_file(input).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn embedded_background_survives_import_history_circuit_and_package_export() {
        let dir = test_directory();
        let input = dir.join("input.package");
        let output = dir.join("output.package");
        let png = ImageBuf::filled(2, 1, [12, 34, 56, 255])
            .unwrap()
            .encode_png()
            .unwrap();
        let hex: String = png.iter().map(|byte| format!("{byte:02x}")).collect();
        fs::write(
            &input,
            format!(r#"<packageB name="Embedded" bckgnddata="{hex}"/>"#),
        )
        .unwrap();
        let mut canvas = Canvas::empty();
        let uid = canvas.scene_mut().add_subpackage(0.0, 0.0);
        canvas.mark_saved();
        assert!(load(&mut canvas, &uid, &input, false).unwrap());
        assert!(canvas.is_modified());
        let check_image = |canvas: &Canvas, id: &str| {
            let Part::SubPackage(part) = &canvas.scene().item_by_id(id).unwrap().kind else {
                panic!("expected package")
            };
            assert_eq!(part.package.bckgnd_data, hex);
            assert_eq!(
                part.background_pixmap.as_ref().unwrap().pixel(0, 0),
                Some([12, 34, 56, 255])
            );
        };
        check_image(&canvas, &uid);
        let source = canvas.to_circ1();
        assert!(source.contains(&format!("BckGndData=\"{hex}\"")));
        let packages = package::packages_from_circ1(&source).0;
        assert_eq!(packages["Embedded"].bckgnd_data, hex);
        fs::remove_file(&input).unwrap();
        let search = SubcSearch::empty().with_memory("Embedded", source.clone());
        let mut parent = Canvas::empty();
        let child = parent
            .scene_mut()
            .add_subcircuit("Embedded", 0.0, 0.0, &search)
            .unwrap();
        let Part::Subcircuit(part) = &parent.scene().item_by_id(&child).unwrap().kind else {
            panic!("expected subcircuit")
        };
        assert_eq!(
            part.background_pixmap.as_ref().unwrap().pixel(0, 0),
            Some([12, 34, 56, 255])
        );
        let mut reopened = Canvas::empty();
        reopened.load_circ1(&source, None).unwrap();
        check_image(&reopened, &uid);
        canvas.undo();
        assert!(!canvas.is_modified());
        canvas.redo();
        check_image(&canvas, &uid);
        save(&reopened, &uid, &output).unwrap();
        let saved = fs::read_to_string(&output).unwrap();
        assert_eq!(package::parse_package_xml(&saved).unwrap().bckgnd_data, hex);
        let mut second = Canvas::empty();
        let target = second.scene_mut().add_subpackage(0.0, 0.0);
        load(&mut second, &target, &output, false).unwrap();
        check_image(&second, &target);
        fs::remove_file(output).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn legacy_embedded_background_is_preserved_in_circuit_and_export() {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("cs-engine")
            .join("tests")
            .join("fixtures")
            .join("components")
            .join("Arduino")
            .join("arduino")
            .join("Uno")
            .join("Uno.sim1");
        let source = fs::read_to_string(&fixture).unwrap();
        let mut canvas = Canvas::empty();
        canvas
            .load_circ1(&source, Some(fixture.to_string_lossy().into_owned()))
            .unwrap();
        let item = canvas
            .scene()
            .items()
            .iter()
            .find(|item| matches!(&item.kind, Part::SubPackage(part) if !part.package.bckgnd_data.is_empty()))
            .unwrap();
        let Part::SubPackage(part) = &item.kind else {
            unreachable!()
        };
        let data = part.package.bckgnd_data.clone();
        assert!(part.background_pixmap.is_some());
        let uid = item.id.clone();
        let mut reopened = Canvas::empty();
        reopened.load_circ1(&canvas.to_circ1(), None).unwrap();
        let Part::SubPackage(part) = &reopened.scene().item_by_id(&uid).unwrap().kind else {
            panic!("expected package")
        };
        assert_eq!(part.package.bckgnd_data, data);
        assert!(part.background_pixmap.is_some());
        let dir = test_directory();
        let output = dir.join("legacy.package");
        save(&reopened, &uid, &output).unwrap();
        assert_eq!(
            package::parse_package_xml(&fs::read_to_string(&output).unwrap())
                .unwrap()
                .bckgnd_data,
            data
        );
        fs::remove_file(output).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn embedded_background_remains_available_when_external_image_disappears() {
        let dir = test_directory();
        let input = dir.join("input.package");
        let output = dir.join("output.package");
        let image = dir.join("external.png");
        let external = ImageBuf::filled(1, 1, [1, 2, 3, 255])
            .unwrap()
            .encode_png()
            .unwrap();
        let embedded = ImageBuf::filled(1, 1, [4, 5, 6, 255])
            .unwrap()
            .encode_png()
            .unwrap();
        let hex: String = embedded.iter().map(|byte| format!("{byte:02x}")).collect();
        fs::write(&image, external).unwrap();
        fs::write(
            &input,
            format!(r#"<packageB background="external.png" bck_data="{hex}"/>"#),
        )
        .unwrap();
        let mut canvas = Canvas::empty();
        let uid = canvas.scene_mut().add_subpackage(0.0, 0.0);
        load(&mut canvas, &uid, &input, false).unwrap();
        let Part::SubPackage(part) = &canvas.scene().item_by_id(&uid).unwrap().kind else {
            panic!("expected package")
        };
        assert_eq!(
            part.background_pixmap.as_ref().unwrap().pixel(0, 0),
            Some([1, 2, 3, 255])
        );
        fs::remove_file(&image).unwrap();
        save(&canvas, &uid, &output).unwrap();
        let exported = package::parse_package_xml(&fs::read_to_string(&output).unwrap()).unwrap();
        assert_eq!(Path::new(&exported.background), image);
        assert_eq!(exported.bckgnd_data, hex);
        let mut reopened = Canvas::empty();
        let target = reopened.scene_mut().add_subpackage(0.0, 0.0);
        load(&mut reopened, &target, &output, false).unwrap();
        let Part::SubPackage(part) = &reopened.scene().item_by_id(&target).unwrap().kind else {
            panic!("expected package")
        };
        assert_eq!(
            part.background_pixmap.as_ref().unwrap().pixel(0, 0),
            Some([4, 5, 6, 255])
        );
        fs::remove_file(input).unwrap();
        fs::remove_file(output).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn existing_simulide_package_files_can_be_imported() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("cs-engine")
            .join("tests")
            .join("fixtures")
            .join("components")
            .join("AVR")
            .join("AVR");
        for parts in [
            ["tiny13", "tiny13.package"],
            ["mega32", "mega32_LS.package"],
        ] {
            let file = fixtures.join(parts[0]).join(parts[1]);
            let xml = fs::read_to_string(&file).unwrap();
            let expected = package::convert_package(&xml).1;
            let parsed = package::parse_package_xml(&xml).unwrap();
            assert_eq!(parsed, expected, "{}", file.display());
        }
    }

    #[test]
    fn relative_background_is_exported_with_a_resolvable_reference() {
        let dir = test_directory();
        let input = dir.join("input.package");
        let output = dir.join("output.package");
        let image = dir.join("bg.png");
        let png = ImageBuf::filled(1, 1, [1, 2, 3, 255])
            .unwrap()
            .encode_png()
            .unwrap();
        fs::write(&image, png).unwrap();
        fs::write(
            &input,
            r#"<packageB name="Test" width="4" height="4" background="bg.png"></packageB>"#,
        )
        .unwrap();
        let mut canvas = Canvas::empty();
        let uid = canvas.scene_mut().add_subpackage(0.0, 0.0);
        load(&mut canvas, &uid, &input, false).unwrap();
        save(&canvas, &uid, &output).unwrap();
        let exported = package::parse_package_xml(&fs::read_to_string(&output).unwrap()).unwrap();
        assert_eq!(Path::new(&exported.background), image);
        let mut reopened = Canvas::empty();
        let id = reopened.scene_mut().add_subpackage(0.0, 0.0);
        load(&mut reopened, &id, &output, false).unwrap();
        let Part::SubPackage(part) = &reopened.scene().item_by_id(&id).unwrap().kind else {
            panic!("expected package")
        };
        assert!(part.background_pixmap.is_some());
        fs::remove_file(input).unwrap();
        fs::remove_file(output).unwrap();
        fs::remove_file(image).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}

pub fn save(canvas: &Canvas, uid: &str, path: &Path) -> Result<(), String> {
    let item = canvas
        .scene()
        .item_by_id(uid)
        .ok_or_else(|| format!("Package '{uid}' no longer exists."))?;
    let Part::SubPackage(subpackage) = &item.kind else {
        return Err(format!("Component '{uid}' is not a package."));
    };
    if !path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("package"))
    {
        return Err("Use a .package file name.".into());
    }
    let mut package = subpackage.package.clone();
    validate_embedded_background(&package.bckgnd_data)?;
    let is_embedded_background = package.background.len() >= 16
        && package.background.len() % 2 == 0
        && package
            .background
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit());
    if !package.background.is_empty()
        && !is_embedded_background
        && !Path::new(&package.background).is_absolute()
    {
        let base = item
            .source_dir
            .as_deref()
            .map(Path::new)
            .or_else(|| canvas.file_path().and_then(|file| Path::new(file).parent()));
        let package_path = Path::new(&package.package_file);
        let package_path = if package_path.is_absolute() {
            Some(package_path.to_path_buf())
        } else {
            base.map(|base| base.join(package_path))
        };
        let directory = package_path
            .as_deref()
            .and_then(Path::parent)
            .or(base)
            .ok_or("Cannot resolve the package background path. Save the circuit first.")?;
        let background = path::absolute(directory.join(&package.background))
            .map_err(|error| format!("Cannot resolve package background: {error}"))?;
        if !background.is_file() && package.bckgnd_data.is_empty() {
            return Err(format!(
                "Package background does not exist: {}",
                background.display()
            ));
        }
        package.background = background
            .to_str()
            .ok_or("Background path is not valid Unicode.")?
            .to_owned();
    }
    let xml = package::package_to_xml(&package);
    let exported = package::parse_package_xml(&xml)
        .map_err(|error| format!("Cannot export package: {error}"))?;
    if exported.pins != package.pins
        || exported.width != package.width
        || exported.height != package.height
        || exported.background != package.background
        || exported.bckgnd_data != package.bckgnd_data
        || exported.name != package.name
        || exported.logic_symbol != package.logic_symbol
        || exported.border != package.border
        || exported.custom_color != package.custom_color
        || exported.subc_type != package.subc_type
        || (!package.bckgndcolor.is_empty() && exported.bckgndcolor != package.bckgndcolor)
    {
        return Err("The package contains data that cannot be exported without changes.".into());
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| format!("Cannot create package {}: {error}", path.display()))?;
    file.write_all(xml.as_bytes()).map_err(|error| {
        format!(
            "Cannot write package {} (may be incomplete): {error}",
            path.display()
        )
    })
}
