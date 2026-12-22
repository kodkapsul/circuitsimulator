//! C++ `MemData` load/save of byte memories (EEPROM, RAM, ROM).

use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;

pub const MEMORY_ROW_BYTES: usize = 16;

/// A memory row independent of the UI's presentation format.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryRow {
    pub address: usize,
    pub bytes: [Option<u8>; MEMORY_ROW_BYTES],
}

pub fn memory_row(data: &[u8], row: usize) -> MemoryRow {
    let address = row.saturating_mul(MEMORY_ROW_BYTES);
    MemoryRow {
        address,
        bytes: std::array::from_fn(|col| {
            address.checked_add(col).and_then(|i| data.get(i)).copied()
        }),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryCellFormat {
    Hex,
    Ascii,
}

/// Update one cell, returning the new byte only if the address and text are valid.
pub fn edit_memory_cell(
    data: &mut [u8],
    address: usize,
    text: &str,
    format: MemoryCellFormat,
) -> Option<u8> {
    let cell = data.get_mut(address)?;
    let value = match format {
        MemoryCellFormat::Hex => u8::from_str_radix(text.trim(), 16).ok()?,
        MemoryCellFormat::Ascii => text.chars().next()? as u8,
    };
    *cell = value;
    Some(value)
}

/// Load `.data` (comma-separated decimals), Intel HEX, or raw `.bin` into `dest`.
/// Does not resize `dest` (C++ `resize=false`).
pub fn load_bytes(path: &Path, dest: &mut [u8]) -> Result<(), String> {
    load_bytes_with(path, dest, false)
}

/// Load memory data, rejecting malformed decimal values and oversized files.
pub fn load_bytes_checked(path: &Path, dest: &mut [u8]) -> Result<(), String> {
    load_bytes_with(path, dest, true)
}

fn load_bytes_with(path: &Path, dest: &mut [u8], checked: bool) -> Result<(), String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext == "data" {
        load_dat(path, dest, checked)
    } else if ext == "hex" || ext == "ihx" {
        load_hex_bytes(path, dest, checked)
    } else {
        load_bin(path, dest, checked)
    }
}

/// Save as `.data` (comma-separated decimals, 16 per line) or raw binary.
pub fn save_bytes(path: &Path, data: &[u8]) -> Result<(), String> {
    save_bytes_with(path, data, false)
}

/// Save memory to a new file without overwriting an existing file.
pub fn save_bytes_new(path: &Path, data: &[u8]) -> Result<(), String> {
    save_bytes_with(path, data, true)
}

fn save_bytes_with(path: &Path, data: &[u8], create_new: bool) -> Result<(), String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let output;
    let bytes = if ext == "data" {
        output = format_dat(data);
        output.as_bytes()
    } else {
        data
    };
    let mut file = OpenOptions::new()
        .write(true)
        .create(!create_new)
        .truncate(!create_new)
        .create_new(create_new)
        .open(path)
        .map_err(|e| format!("Cannot create file {}: {e}", path.display()))?;
    file.write_all(bytes).map_err(|e| {
        format!(
            "Cannot write file {} (may be incomplete): {e}",
            path.display()
        )
    })
}

fn load_dat(path: &Path, dest: &mut [u8], checked: bool) -> Result<(), String> {
    let src = std::fs::read_to_string(path)
        .map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    let mut addr = 0usize;
    for (line_number, line) in src.lines().enumerate() {
        let line = line.replace('\t', "").replace(' ', "");
        if line.is_empty() {
            continue;
        }
        for sdata in line.split(',') {
            if sdata.is_empty() {
                continue;
            }
            let val = match sdata.parse::<i32>() {
                Ok(val) if !checked || (0..=255).contains(&val) => val,
                _ if checked => {
                    return Err(format!(
                        "Invalid byte '{sdata}' on line {}",
                        line_number + 1
                    ));
                }
                _ => continue,
            };
            if addr >= dest.len() {
                if checked {
                    return Err(format!("Memory data exceeds {} bytes", dest.len()));
                }
                crate::logging::log_sim(format!(
                    "\nMemData::loadDat: Data doesn't fit in Memory {}\n",
                    dest.len().saturating_sub(1)
                ));
                return Ok(());
            }
            dest[addr] = val as u8;
            addr += 1;
        }
    }
    Ok(())
}

fn load_hex_bytes(path: &Path, dest: &mut [u8], checked: bool) -> Result<(), String> {
    let src = std::fs::read_to_string(path)
        .map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    if checked {
        let mut base = 0usize;
        for (index, line) in src.lines().enumerate() {
            let line = line.replace(' ', "");
            if line.is_empty() {
                continue;
            }
            let invalid = || format!("Invalid Intel HEX record on line {}", index + 1);
            if !line.is_ascii() || !line.starts_with(':') || line.len() < 11 {
                return Err(invalid());
            }
            let count = usize::from_str_radix(&line[1..3], 16).map_err(|_| invalid())?;
            if line.len() != 11 + count * 2 {
                return Err(invalid());
            }
            let address = usize::from_str_radix(&line[3..7], 16).map_err(|_| invalid())?;
            let kind = u8::from_str_radix(&line[7..9], 16).map_err(|_| invalid())?;
            match kind {
                0 if base.saturating_add(address).saturating_add(count) > dest.len() => {
                    return Err(format!("Memory data exceeds {} bytes", dest.len()));
                }
                0 => {}
                1 if count == 0 => break,
                4 if count == 2 => {
                    base = usize::from_str_radix(&line[9..13], 16).map_err(|_| invalid())? << 16;
                }
                _ => {
                    return Err(format!(
                        "Unsupported Intel HEX record on line {}",
                        index + 1
                    ));
                }
            }
        }
    }
    let mut words = vec![0u16; dest.len()];
    cs_mcu::load_hex(&src, &mut words, false, 8).map_err(|e| e.to_string())?;
    for (i, w) in words.iter().enumerate() {
        if i < dest.len() {
            dest[i] = *w as u8;
        }
    }
    Ok(())
}

fn load_bin(path: &Path, dest: &mut [u8], checked: bool) -> Result<(), String> {
    let ba = std::fs::read(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    if checked && ba.len() > dest.len() {
        return Err(format!("Memory data exceeds {} bytes", dest.len()));
    }
    let n = ba.len().min(dest.len());
    dest[..n].copy_from_slice(&ba[..n]);
    if ba.len() > dest.len() {
        crate::logging::log_sim(format!(
            "\nMemData::loadBin: Data doesn't fit in Memory {}\n",
            dest.len().saturating_sub(1)
        ));
    }
    Ok(())
}

fn format_dat(data: &[u8]) -> String {
    let mut output = String::new();
    for (i, val) in data.iter().enumerate() {
        output.push_str(&format!("{val:4}"));
        if (i + 1) % 16 == 0 {
            output.push('\n');
        } else if i + 1 < data.len() {
            output.push(',');
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_rows_preserve_partial_and_empty_cells() {
        let data: Vec<u8> = (0..18).collect();
        let row = memory_row(&data, 1);
        assert_eq!(row.address, 16);
        assert_eq!(&row.bytes[..3], &[Some(16), Some(17), None]);
        assert!(memory_row(&data, 2).bytes.iter().all(Option::is_none));
    }

    #[test]
    fn memory_cell_edits_reject_invalid_values_without_mutation() {
        let mut data = [0u8, 1];
        assert_eq!(
            edit_memory_cell(&mut data, 0, " ff ", MemoryCellFormat::Hex),
            Some(255)
        );
        assert_eq!(
            edit_memory_cell(&mut data, 1, "A", MemoryCellFormat::Ascii),
            Some(b'A')
        );
        assert_eq!(
            edit_memory_cell(&mut data, 0, "100", MemoryCellFormat::Hex),
            None
        );
        assert_eq!(
            edit_memory_cell(&mut data, 1, "", MemoryCellFormat::Ascii),
            None
        );
        assert_eq!(
            edit_memory_cell(&mut data, 2, "00", MemoryCellFormat::Hex),
            None
        );
        assert_eq!(data, [255, b'A']);
    }

    #[test]
    fn data_file_roundtrip() {
        let dir = std::env::temp_dir().join(format!("cs-memdata-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("t.data");
        let data = vec![1u8, 2, 3, 10, 255];
        save_bytes(&path, &data).unwrap();
        let mut dest = vec![0u8; 8];
        load_bytes(&path, &mut dest).unwrap();
        assert_eq!(&dest[..5], &data[..]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bin_file_roundtrip() {
        let dir = std::env::temp_dir().join(format!("cs-memdata-bin-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("t.bin");
        let data = vec![0xAAu8, 0xBB, 0xCC];
        save_bytes(&path, &data).unwrap();
        let mut dest = vec![0u8; 4];
        load_bytes(&path, &mut dest).unwrap();
        assert_eq!(&dest[..3], &data[..]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
