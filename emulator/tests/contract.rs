//! The two checked executables of `rattle/contract-dot` on the emulator, against a dot product
//! computed here and against the processor.

use std::path::PathBuf;

fn executable(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../rattle/contract-dot").join(name)
}

/// Inputs of 0, 2, 6, 1,000 and 8,192 bytes: the first half is one vector, the second the other.
fn inputs() -> Vec<Vec<u8>> {
    let mut seed = 3u32;
    let mut next = || {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
        (seed >> 16) as u8
    };
    let mut all = vec![Vec::new(), vec![255, 255], vec![1, 2, 3, 4, 5, 6]];
    all.push((0..1000).map(|_| next()).collect());
    all.push(vec![255; 8192]);
    all
}

fn expected(input: &[u8]) -> Vec<u8> {
    let (a, b) = input.split_at(input.len() / 2);
    let sum: u64 = a.iter().zip(b).map(|(x, y)| *x as u64 * *y as u64).sum();
    format!("{sum}\n").into_bytes()
}

#[test]
fn emulated_output_is_the_dot_product() {
    for name in ["dot", "dot-o3"] {
        let elf = std::fs::read(executable(name)).unwrap();
        for input in inputs() {
            let out = x86emu::run(&elf, &input, u64::MAX);
            assert_eq!(out.exit, x86emu::Exit::Code(0));
            assert_eq!(out.stdout, expected(&input));
        }
    }
}

#[test]
fn an_odd_or_long_input_exits_with_two() {
    for name in ["dot", "dot-o3"] {
        let elf = std::fs::read(executable(name)).unwrap();
        for input in [vec![1u8; 3], vec![1u8; 8194]] {
            let out = x86emu::run(&elf, &input, u64::MAX);
            assert_eq!(out.exit, x86emu::Exit::Code(2));
            assert!(out.stdout.is_empty());
        }
    }
}

#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
fn emulated_run_agrees_with_the_processor() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    for name in ["dot", "dot-o3"] {
        let elf = std::fs::read(executable(name)).unwrap();
        for input in inputs().into_iter().chain([vec![1u8; 3]]) {
            let mut child = Command::new(executable(name)).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
            let mut stdin = child.stdin.take().unwrap();
            let bytes = input.clone();
            let writer = std::thread::spawn(move || stdin.write_all(&bytes).unwrap());
            let native = child.wait_with_output().unwrap();
            writer.join().unwrap();
            let out = x86emu::run(&elf, &input, u64::MAX);
            assert_eq!(Some(match out.exit { x86emu::Exit::Code(c) => c as i32, _ => -1 }), native.status.code());
            assert_eq!(out.stdout, native.stdout);
        }
    }
}
