//! Builds small static x86-64 executables for the tests, and runs them on the processor.

#![allow(dead_code)]

pub const CODE: u64 = 0x40_1000;

/// `mov edi, 7; mov eax, 60; syscall`, which exits with status 7.
pub const EXIT_7: [u8; 12] = [0xBF, 7, 0, 0, 0, 0xB8, 60, 0, 0, 0, 0x0F, 0x05];

fn pages(len: usize) -> u64 {
    (len.max(1) as u64 + 0xFFF) & !0xFFF
}

/// The address of the read-only segment of an executable with `code_len` bytes of code.
pub fn constants(code_len: usize) -> u64 {
    CODE + pages(code_len)
}

/// The address of its writable segment.
pub fn data(code_len: usize) -> u64 {
    constants(code_len) + 0x1000
}

/// A static executable with `code` in an executable segment, eight zero bytes in a read-only one,
/// and `data` followed by `zeroed` zero bytes in a writable one.
pub fn executable(code: &[u8], data_bytes: &[u8], zeroed: usize) -> Vec<u8> {
    let constants_at = 0x1000 + pages(code.len());
    let data_at = constants_at + 0x1000;
    let mut file = vec![0u8; (data_at + pages(data_bytes.len())) as usize];
    file[..8].copy_from_slice(b"\x7fELF\x02\x01\x01\x00");
    let header: [(usize, u64, usize); 8] = [
        (0x10, 2, 2),
        (0x12, 62, 2),
        (0x14, 1, 4),
        (0x18, CODE, 8),
        (0x20, 64, 8),
        (0x34, 64, 2),
        (0x36, 56, 2),
        (0x38, 3, 2),
    ];
    for (at, value, size) in header {
        file[at..at + size].copy_from_slice(&value.to_le_bytes()[..size]);
    }
    let segments = [
        (5u32, 0x1000u64, code.len(), code.len()),
        (4, constants_at, 8, 8),
        (6, data_at, data_bytes.len(), data_bytes.len() + zeroed),
    ];
    for (i, (flags, offset, in_file, in_memory)) in segments.into_iter().enumerate() {
        let at = 64 + 56 * i;
        let address = CODE - 0x1000 + offset;
        file[at..at + 4].copy_from_slice(&1u32.to_le_bytes());
        file[at + 4..at + 8].copy_from_slice(&flags.to_le_bytes());
        let fields = [(8, offset), (0x10, address), (0x18, address), (0x20, in_file as u64), (0x28, in_memory as u64), (0x30, 0x1000)];
        for (field, value) in fields {
            file[at + field..at + field + 8].copy_from_slice(&value.to_le_bytes());
        }
    }
    file[0x1000..0x1000 + code.len()].copy_from_slice(code);
    file[data_at as usize..data_at as usize + data_bytes.len()].copy_from_slice(data_bytes);
    file
}

/// Runs `program` on the processor with no input, and returns its output and how it ended.
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
pub fn on_the_processor(name: &str, program: &[u8]) -> std::process::Output {
    use std::os::unix::fs::PermissionsExt;

    let path = std::env::temp_dir().join(format!("prove-rattle-{name}-{}", std::process::id()));
    std::fs::write(&path, program).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    let output = std::process::Command::new(&path).stdin(std::process::Stdio::null()).output().unwrap();
    std::fs::remove_file(&path).unwrap();
    output
}
