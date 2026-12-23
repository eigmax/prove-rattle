//! The transformer executable on the emulator, against the integer reference in Python and
//! against the processor.
//!
//! `ml/vectors.txt` holds, for each prompt, the number of tokens to generate, the prompt tokens
//! and the tokens that `ml/llm.py` generates.

use std::path::PathBuf;

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

struct Vector {
    input: Vec<u8>,
    output: Vec<u8>,
}

fn vectors() -> Vec<Vector> {
    let model = std::fs::read(repository().join("ml/stories260K.rtlm")).unwrap();
    let text = std::fs::read_to_string(repository().join("ml/vectors.txt")).unwrap();
    let words = |field: &str| -> Vec<u16> { field.split_whitespace().map(|t| t.parse().unwrap()).collect() };
    let bytes = |tokens: &[u16]| -> Vec<u8> { tokens.iter().flat_map(|t| t.to_le_bytes()).collect() };
    text.lines()
        .map(|line| {
            let fields: Vec<&str> = line.split(';').collect();
            let count: u32 = fields[0].parse().unwrap();
            let prompt = words(fields[1]);
            let mut input = model.clone();
            input.extend_from_slice(&(prompt.len() as u32).to_le_bytes());
            input.extend_from_slice(&count.to_le_bytes());
            input.extend_from_slice(&bytes(&prompt));
            Vector { input, output: bytes(&words(fields[2])) }
        })
        .collect()
}

fn executable(name: &str) -> Vec<u8> {
    std::fs::read(repository().join("rattle/transformer").join(name)).unwrap()
}

#[test]
fn emulated_tokens_are_the_reference_tokens() {
    let elf = executable("transformer-o3");
    for vector in vectors() {
        let out = x86emu::run(&elf, &vector.input, u64::MAX);
        assert_eq!(out.exit, x86emu::Exit::Code(0));
        assert_eq!(out.stdout, vector.output);
    }
}

#[test]
fn the_dev_build_gives_the_same_tokens() {
    let elf = executable("transformer-dev");
    let vector = &vectors()[1];
    let out = x86emu::run(&elf, &vector.input, u64::MAX);
    assert_eq!(out.exit, x86emu::Exit::Code(0));
    assert_eq!(out.stdout, vector.output);
}

#[test]
fn a_bad_input_exits_with_two() {
    let elf = executable("transformer-o3");
    let mut input = vectors().remove(0).input;
    for cut in [0, 10, 64, input.len() - 1] {
        let out = x86emu::run(&elf, &input[..cut], u64::MAX);
        assert_eq!(out.exit, x86emu::Exit::Code(2));
        assert!(out.stdout.is_empty());
    }
    input[0] ^= 1;
    assert_eq!(x86emu::run(&elf, &input, u64::MAX).exit, x86emu::Exit::Code(2));
}

/// `run` takes the inner-product loops through one form for the whole loop, and `run_observed`
/// takes every instruction on its own. Both must count the same instructions.
#[test]
fn an_observed_run_is_the_same_run() {
    let elf = executable("transformer-o3");
    let vector = &vectors()[1];
    let plain = x86emu::run(&elf, &vector.input, u64::MAX);
    let mut seen = 0u64;
    let observed = x86emu::run_observed(&elf, &vector.input, u64::MAX, |_, _, _| seen += 1);
    assert_eq!(observed.exit, plain.exit);
    assert_eq!(observed.stdout, plain.stdout);
    assert_eq!(observed.insns, plain.insns);
    assert_eq!(seen, plain.insns);
}

/// A limit that ends the run inside a loop ends it after exactly that many instructions and at
/// the same instruction, however the loop is run.
#[test]
fn a_limit_stops_both_runs_at_the_same_instruction() {
    let elf = executable("transformer-o3");
    let vector = &vectors()[1];
    for i in 0..48u64 {
        let limit = 1_500_000 + 104_729 * i;
        let plain = x86emu::run(&elf, &vector.input, limit);
        let observed = x86emu::run_observed(&elf, &vector.input, limit, |_, _, _| {});
        assert_eq!(plain.exit, x86emu::Exit::Limit);
        assert_eq!(plain.insns, limit);
        assert_eq!(observed.insns, limit);
        assert_eq!(plain.stack, observed.stack, "limit {limit}");
    }
}

#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
fn emulated_run_agrees_with_the_processor() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    for name in ["transformer-o3", "transformer-dev"] {
        let path = repository().join("rattle/transformer").join(name);
        let elf = std::fs::read(&path).unwrap();
        for vector in vectors().iter().take(3) {
            let mut child = Command::new(&path).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
            let mut stdin = child.stdin.take().unwrap();
            let input = vector.input.clone();
            let writer = std::thread::spawn(move || stdin.write_all(&input).unwrap());
            let native = child.wait_with_output().unwrap();
            writer.join().unwrap();
            let out = x86emu::run(&elf, &vector.input, u64::MAX);
            assert_eq!(native.status.code(), Some(0));
            assert_eq!(out.exit, x86emu::Exit::Code(0));
            assert_eq!(out.stdout, native.stdout);
        }
    }
}
