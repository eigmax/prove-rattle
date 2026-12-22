//! Runs small hand-assembled executables that break the rules which let the emulator decode each
//! address once: the program may not write its read-only or executable segments, and it may run
//! only its executable segment. On x86-64 Linux the processor must stop each of them too.

use x86emu::{run, Exit};

const CODE: u64 = 0x40_1000;
const CONSTANTS: u64 = 0x40_2000;
const DATA: u64 = 0x40_3000;

/// `mov edi, 7; mov eax, 60; syscall`, which exits with status 7.
const EXIT_7: [u8; 12] = [0xBF, 7, 0, 0, 0, 0xB8, 60, 0, 0, 0, 0x0F, 0x05];

/// A static executable with `code` in an executable segment, eight zero bytes in a read-only one
/// and `data` in a writable one.
fn executable(code: &[u8], data: &[u8]) -> Vec<u8> {
    let mut file = vec![0u8; 0x4000];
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
    let segments = [(5u32, 0x1000u64, CODE, code.len()), (4, 0x2000, CONSTANTS, 8), (6, 0x3000, DATA, data.len())];
    for (i, (flags, offset, address, size)) in segments.into_iter().enumerate() {
        let at = 64 + 56 * i;
        file[at..at + 4].copy_from_slice(&1u32.to_le_bytes());
        file[at + 4..at + 8].copy_from_slice(&flags.to_le_bytes());
        for (field, value) in [(8, offset), (0x10, address), (0x18, address), (0x20, size as u64), (0x28, size as u64), (0x30, 0x1000)] {
            file[at + field..at + field + 8].copy_from_slice(&value.to_le_bytes());
        }
    }
    file[0x1000..0x1000 + code.len()].copy_from_slice(code);
    file[0x3000..0x3000 + data.len()].copy_from_slice(data);
    file
}

/// `code` followed by the exit with status 7.
fn then_exit(code: &[u8]) -> Vec<u8> {
    [code, &EXIT_7].concat()
}

/// `mov byte ptr [address], 0x90` at `CODE`, by a `rip`-relative operand.
fn store_at(address: u64) -> [u8; 7] {
    let offset = (address as i64 - (CODE as i64 + 7)) as i32;
    let o = offset.to_le_bytes();
    [0xC6, 0x05, o[0], o[1], o[2], o[3], 0x90]
}

/// Each program, and whether it should exit with status 7 rather than be stopped.
fn programs() -> Vec<(&'static str, Vec<u8>, bool)> {
    let jump_to_data = {
        let o = ((DATA - (CODE + 7)) as u32).to_le_bytes();
        vec![0x48, 0x8D, 0x05, o[0], o[1], o[2], o[3], 0xFF, 0xE0]
    };
    vec![
        ("exits", executable(&EXIT_7, &[]), true),
        ("writes its data", executable(&then_exit(&store_at(DATA)), &[0]), true),
        ("writes the instruction that follows", executable(&then_exit(&store_at(CODE + 7)), &[]), false),
        ("writes a read-only segment", executable(&then_exit(&store_at(CONSTANTS)), &[]), false),
        ("jumps into its data", executable(&jump_to_data, &EXIT_7), false),
    ]
}

#[test]
fn only_writable_memory_is_written_and_only_code_runs() {
    for (name, program, exits) in programs() {
        let out = run(&program, b"", 1000);
        if exits {
            assert_eq!(out.exit, Exit::Code(7), "{name}");
        } else {
            assert!(matches!(out.exit, Exit::Fault(..)), "{name}: {:?}", out.exit);
        }
    }
}

#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
fn the_processor_stops_the_same_programs() {
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::process::ExitStatusExt;

    for (i, (name, program, exits)) in programs().into_iter().enumerate() {
        let path = std::env::temp_dir().join(format!("prove-rattle-image-{i}-{}", std::process::id()));
        std::fs::write(&path, &program).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        let status = std::process::Command::new(&path).status().unwrap();
        std::fs::remove_file(&path).unwrap();
        if exits {
            assert_eq!(status.code(), Some(7), "{name}");
        } else {
            assert_eq!(status.signal(), Some(11), "{name}");
        }
    }
}
