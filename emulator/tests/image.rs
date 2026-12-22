//! Runs small hand-assembled executables that break the rules which let the emulator decode each
//! address once: the program may not write its read-only or executable segments, and it may run
//! only its executable segment. On x86-64 Linux the processor must stop each of them too.

mod common;
use common::{executable, CODE, EXIT_7};
use x86emu::{run, Exit};

/// The segments of a program whose code fits one page.
const CONSTANTS: u64 = CODE + 0x1000;
const DATA: u64 = CODE + 0x2000;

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
        ("exits", executable(&EXIT_7, &[], 0), true),
        ("writes its data", executable(&then_exit(&store_at(DATA)), &[0], 0), true),
        ("writes the instruction that follows", executable(&then_exit(&store_at(CODE + 7)), &[], 0), false),
        ("writes a read-only segment", executable(&then_exit(&store_at(CONSTANTS)), &[], 0), false),
        ("jumps into its data", executable(&jump_to_data, &EXIT_7, 0), false),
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
    use std::os::unix::process::ExitStatusExt;

    for (i, (name, program, exits)) in programs().into_iter().enumerate() {
        let status = common::on_the_processor(&format!("image-{i}"), &program).status;
        if exits {
            assert_eq!(status.code(), Some(7), "{name}");
        } else {
            assert_eq!(status.signal(), Some(11), "{name}");
        }
    }
}
