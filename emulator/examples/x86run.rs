//! Runs an x86-64 Linux executable on the emulator, outside the zkVM.
//!
//! ```text
//! cargo run --release -p x86emu --example x86run -- EXECUTABLE [INSTRUCTION LIMIT] < INPUT
//! ```
//!
//! Standard output and standard error of the program go to the same streams here, followed by
//! one line on standard error about how the run ended.

use std::io::{Read, Write};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let elf = std::fs::read(&args[1]).expect("can't read the executable");
    let mut input = Vec::new();
    std::io::stdin().read_to_end(&mut input).unwrap();
    let limit: u64 = args.get(2).map(|s| s.parse().unwrap()).unwrap_or(u64::MAX);
    let out = x86emu::run(&elf, &input, limit);
    std::io::stdout().write_all(&out.stdout).unwrap();
    std::io::stderr().write_all(&out.stderr).unwrap();
    eprintln!(
        "[x86emu] exit={:?} instructions={} system calls={} mapped bytes={} unknown system calls={:?}",
        out.exit, out.insns, out.syscalls, out.mapped_bytes, out.unknown_syscalls
    );
}
