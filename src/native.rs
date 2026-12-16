use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use crate::bytecode::BytecodeModule;

/// 8-byte footer magic marking a standalone Likha native executable.
/// Layout at end of file:
/// `[host executable bytes][.lbc payload bytes][payload_len: u64 LE][b"LKEXEV07"]`
pub const NATIVE_TRAILER_MAGIC: &[u8; 8] = b"LKEXEV07";
const TRAILER_SIZE: usize = 16;

/// Returns the clean host binary prefix, stripping any previously embedded `.lbc` payload.
pub fn strip_embedded_payload(exe_bytes: &[u8]) -> &[u8] {
    if exe_bytes.len() < TRAILER_SIZE {
        return exe_bytes;
    }
    let magic_start = exe_bytes.len() - 8;
    if &exe_bytes[magic_start..] != NATIVE_TRAILER_MAGIC {
        return exe_bytes;
    }
    let len_start = exe_bytes.len() - TRAILER_SIZE;
    let payload_len = u64::from_le_bytes([
        exe_bytes[len_start],
        exe_bytes[len_start + 1],
        exe_bytes[len_start + 2],
        exe_bytes[len_start + 3],
        exe_bytes[len_start + 4],
        exe_bytes[len_start + 5],
        exe_bytes[len_start + 6],
        exe_bytes[len_start + 7],
    ]) as usize;

    let total_embedded = match payload_len.checked_add(TRAILER_SIZE) {
        Some(n) if n <= exe_bytes.len() => n,
        _ => return exe_bytes,
    };

    &exe_bytes[..exe_bytes.len() - total_embedded]
}

/// Appends an encoded `.lbc` payload and `LKEXEV07` trailer to a host native executable.
pub fn bundle_bytes(host_exe_bytes: &[u8], lbc_bytes: &[u8]) -> Vec<u8> {
    let clean_host = strip_embedded_payload(host_exe_bytes);
    let mut out = Vec::with_capacity(clean_host.len() + lbc_bytes.len() + TRAILER_SIZE);
    out.extend_from_slice(clean_host);
    out.extend_from_slice(lbc_bytes);
    out.extend_from_slice(&(lbc_bytes.len() as u64).to_le_bytes());
    out.extend_from_slice(NATIVE_TRAILER_MAGIC);
    out
}

/// Extracts an embedded `.lbc` payload from an in-memory executable buffer, if present.
pub fn extract_embedded_lbc(exe_bytes: &[u8]) -> Result<Option<Vec<u8>>, String> {
    if exe_bytes.len() < TRAILER_SIZE {
        return Ok(None);
    }
    let magic_start = exe_bytes.len() - 8;
    if &exe_bytes[magic_start..] != NATIVE_TRAILER_MAGIC {
        return Ok(None);
    }

    let len_start = exe_bytes.len() - TRAILER_SIZE;
    let payload_len = u64::from_le_bytes([
        exe_bytes[len_start],
        exe_bytes[len_start + 1],
        exe_bytes[len_start + 2],
        exe_bytes[len_start + 3],
        exe_bytes[len_start + 4],
        exe_bytes[len_start + 5],
        exe_bytes[len_start + 6],
        exe_bytes[len_start + 7],
    ]) as usize;

    let total_embedded = payload_len
        .checked_add(TRAILER_SIZE)
        .ok_or_else(|| "Corrupt standalone Likha executable: payload size overflow.".to_string())?;
    if total_embedded > exe_bytes.len() {
        return Err(
            "Corrupt standalone Likha executable: embedded bytecode length exceeds file size."
                .to_string(),
        );
    }

    let payload_start = exe_bytes.len() - total_embedded;
    Ok(Some(exe_bytes[payload_start..len_start].to_vec()))
}

/// Builds a standalone native executable at `output_path` by bundling `module` into `host_exe`.
pub fn build_standalone_executable(
    host_exe: &Path,
    module: &BytecodeModule,
    output_path: &Path,
) -> Result<usize, String> {
    module.validate().map_err(|e| e.to_string())?;
    let lbc_bytes = module.encode();

    let host_bytes = fs::read(host_exe).map_err(|e| {
        format!(
            "Could not read Likha host runtime '{}': {}",
            host_exe.display(),
            e
        )
    })?;

    let bundled = bundle_bytes(&host_bytes, &lbc_bytes);
    if let Some(parent) = output_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| {
                format!(
                    "Could not create output directory '{}': {}",
                    parent.display(),
                    e
                )
            })?;
        }
    }

    fs::write(output_path, &bundled).map_err(|e| {
        format!(
            "Could not write executable '{}': {}",
            output_path.display(),
            e
        )
    })?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(output_path)
            .map_err(|e| format!("Could not read permissions: {}", e))?
            .permissions();
        perms.set_mode(0o755);
        fs::set_permissions(output_path, perms)
            .map_err(|e| format!("Could not mark executable: {}", e))?;
    }

    Ok(bundled.len())
}

/// Checks if the currently running binary has an embedded Likha `.lbc` payload (O(1) tail seek).
pub fn load_self_embedded_module() -> Result<Option<BytecodeModule>, String> {
    let exe_path = match std::env::current_exe() {
        Ok(path) => path,
        Err(_) => return Ok(None),
    };
    load_embedded_module_from_file(&exe_path)
}

/// Reads an embedded `.lbc` module from the tail of `exe_path` without loading the whole binary.
pub fn load_embedded_module_from_file(exe_path: &Path) -> Result<Option<BytecodeModule>, String> {
    let mut file = File::open(exe_path)
        .map_err(|e| format!("Could not open '{}': {}", exe_path.display(), e))?;
    let file_len = file
        .metadata()
        .map_err(|e| format!("Could not inspect '{}': {}", exe_path.display(), e))?
        .len();

    if file_len < TRAILER_SIZE as u64 {
        return Ok(None);
    }

    file.seek(SeekFrom::End(-(TRAILER_SIZE as i64)))
        .map_err(|e| format!("Seek failed: {}", e))?;
    let mut trailer = [0u8; TRAILER_SIZE];
    file.read_exact(&mut trailer)
        .map_err(|e| format!("Read trailer failed: {}", e))?;

    if &trailer[8..] != NATIVE_TRAILER_MAGIC {
        return Ok(None);
    }

    let payload_len = u64::from_le_bytes([
        trailer[0], trailer[1], trailer[2], trailer[3], trailer[4], trailer[5], trailer[6],
        trailer[7],
    ]);

    let total_embedded = payload_len
        .checked_add(TRAILER_SIZE as u64)
        .ok_or_else(|| "Corrupt standalone Likha executable: payload size overflow.".to_string())?;
    if total_embedded > file_len {
        return Err(
            "Corrupt standalone Likha executable: embedded bytecode exceeds binary size."
                .to_string(),
        );
    }

    file.seek(SeekFrom::Start(file_len - total_embedded))
        .map_err(|e| format!("Seek to payload failed: {}", e))?;
    let mut payload = vec![0u8; payload_len as usize];
    file.read_exact(&mut payload)
        .map_err(|e| format!("Read payload failed: {}", e))?;

    let module = BytecodeModule::decode(&payload).map_err(|e| e.to_string())?;
    Ok(Some(module))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bytecode::{Constant, FunctionChunk, Instruction, Span};

    #[test]
    fn bundles_extracts_and_strips_embedded_lbc_payload() {
        let fake_host = b"MZ\x90\x00FAKE_NATIVE_BINARY_HEADER_AND_CODE";
        let mut main = FunctionChunk::new("<main>", 0);
        let c0 = main.add_constant(Constant::String("Hello Native".into()));
        main.emit(Instruction::LoadConst(c0), Span::new(1, 1));
        main.emit(Instruction::Print, Span::new(1, 1));
        main.emit(Instruction::LoadNull, Span::new(1, 1));
        main.emit(Instruction::Return, Span::new(1, 1));

        let module = BytecodeModule::new(main, true);
        let lbc = module.encode();

        assert_eq!(extract_embedded_lbc(fake_host).unwrap(), None);

        let bundled = bundle_bytes(fake_host, &lbc);
        assert_eq!(strip_embedded_payload(&bundled), fake_host);

        let extracted = extract_embedded_lbc(&bundled)
            .unwrap()
            .expect("expected embedded lbc");
        let decoded = BytecodeModule::decode(&extracted).unwrap();
        assert_eq!(decoded, module);

        // Re-bundling an already bundled binary must replace (not nest) the payload.
        let rebundled = bundle_bytes(&bundled, &lbc);
        assert_eq!(rebundled, bundled);
    }
}
