//! Runs the checked-in Fibonacci executable on the emulator, and beside the processor where
//! that is x86-64 Linux.

use x86emu::{run, Exit};

const FIB: &[u8] = include_bytes!("../../rattle/fib/fib");

fn fib(n: u32) -> u64 {
    let (mut a, mut b) = (0u64, 1u64);
    for _ in 0..n {
        (a, b) = (b, a.wrapping_add(b));
    }
    a
}

#[test]
fn emulated_output_is_the_fibonacci_number() {
    for n in [0u32, 1, 2, 10, 93, 94, 1000, 50_000] {
        let out = run(FIB, format!("{n}\n").as_bytes(), u64::MAX);
        assert_eq!(out.exit, Exit::Code(0), "n = {n}");
        assert_eq!(out.stdout, format!("{}\n", fib(n)).into_bytes(), "n = {n}");
    }
}

#[test]
fn bad_input_exits_with_two() {
    for input in ["", "x\n", "12a", "4294967296\n"] {
        let out = run(FIB, input.as_bytes(), u64::MAX);
        assert_eq!(out.exit, Exit::Code(2), "input = {input:?}");
        assert!(out.stdout.is_empty());
    }
}

#[test]
fn the_limit_stops_a_run() {
    let out = run(FIB, b"1000000\n", 100_000);
    assert_eq!(out.exit, Exit::Limit);
    assert_eq!(out.insns, 100_000);
}

#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
fn emulated_run_agrees_with_the_processor() {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Command, Stdio};

    let path = std::env::temp_dir().join(format!("prove-rattle-fib-{}", std::process::id()));
    std::fs::write(&path, FIB).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    for input in ["0\n", "7", "93\n", "123456\n", "nope\n", ""] {
        let mut child =
            Command::new(&path).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        let native = child.wait_with_output().unwrap();
        let emulated = run(FIB, input.as_bytes(), u64::MAX);
        assert_eq!(emulated.stdout, native.stdout, "input = {input:?}");
        assert_eq!(emulated.exit, Exit::Code(native.status.code().unwrap() as u8), "input = {input:?}");
    }
    std::fs::remove_file(&path).unwrap();
}
