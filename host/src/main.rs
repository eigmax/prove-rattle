//! Executes, proves and verifies a run of an x86-64 executable built by the Rattle compiler.
//!
//! ```text
//! prove-rattle [--elf PATH] [--n N | --input FILE] [--expect FILE]
//!              [--prove none|core|compressed|groth16|plonk] [--save PROOF]
//! ```
//!
//! With `--n` the program is taken to be the Fibonacci example: its input is `N` in decimal, and
//! its output is checked against a Fibonacci number computed here. With `--expect` the output is
//! compared with the bytes of a file.

use sha2::{Digest, Sha256};
use std::time::Instant;
use zkm_sdk::{include_elf, utils, HashableKey, ProverClient, ZKMStdin};

const GUEST: &[u8] = include_elf!("rattle-x86-guest");
const DEFAULT_ELF: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../rattle/fib/fib-o3");

struct Options {
    elf: String,
    n: Option<u32>,
    input: Option<String>,
    expect: Option<String>,
    prove: String,
    save: Option<String>,
}

fn options() -> Options {
    let mut it = Options {
        elf: DEFAULT_ELF.to_string(),
        n: None,
        input: None,
        expect: None,
        prove: "none".to_string(),
        save: Some("proof.bin".to_string()),
    };
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        let value = args.next().unwrap_or_else(|| panic!("{flag} needs a value"));
        match flag.as_str() {
            "--elf" => it.elf = value,
            "--n" => it.n = Some(value.parse().expect("--n takes a number below 2^32")),
            "--input" => it.input = Some(value),
            "--expect" => it.expect = Some(value),
            "--prove" => it.prove = value,
            "--save" => it.save = Some(value),
            _ => panic!("unknown option {flag}"),
        }
    }
    it
}

fn fib(n: u32) -> u64 {
    let (mut a, mut b) = (0u64, 1u64);
    for _ in 0..n {
        (a, b) = (b, a.wrapping_add(b));
    }
    a
}

/// The output as text if it is printable text, and otherwise as 16-bit words.
fn show(stdout: &[u8]) -> String {
    match std::str::from_utf8(stdout) {
        Ok(text) if text.chars().all(|c| c == '\n' || !c.is_control()) => format!("{text:?}"),
        _ if stdout.len() % 2 == 0 => {
            let words: Vec<u16> = stdout.chunks(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect();
            format!("16-bit words {words:?}")
        }
        _ => format!("bytes {}", hex::encode(stdout)),
    }
}

fn main() {
    utils::setup_logger();
    let options = options();
    let program = std::fs::read(&options.elf).expect("can't read the x86-64 executable");
    let input = match (&options.n, &options.input) {
        (Some(n), None) => format!("{n}\n").into_bytes(),
        (None, Some(path)) => std::fs::read(path).expect("can't read the input"),
        (None, None) => Vec::new(),
        _ => panic!("give --n or --input, not both"),
    };

    let mut stdin = ZKMStdin::new();
    stdin.write_vec(program.clone());
    stdin.write_vec(input.clone());

    let client = ProverClient::new();
    let start = Instant::now();
    let (mut values, report) = client.execute(GUEST, &stdin).run().expect("the guest failed");
    let execute_seconds = start.elapsed().as_secs_f64();
    let cycles = report.total_instruction_count();

    let elf_hash = values.read::<[u8; 32]>();
    let input_hash = values.read::<[u8; 32]>();
    let status = values.read::<u32>();
    let instructions = values.read::<u64>();
    let stdout = values.read::<Vec<u8>>();
    assert_eq!(elf_hash, <[u8; 32]>::from(Sha256::digest(&program)));
    assert_eq!(input_hash, <[u8; 32]>::from(Sha256::digest(&input)));

    println!("x86-64 executable   sha256 {}", hex::encode(elf_hash));
    println!("standard input      sha256 {}  ({} bytes)", hex::encode(input_hash), input.len());
    println!("exit status         {status}");
    println!("standard output     {}", show(&stdout));
    println!("x86 instructions    {instructions}");
    println!("zkVM cycles         {cycles}  ({:.1} per x86 instruction)", cycles as f64 / instructions as f64);
    println!("executor time       {execute_seconds:.2} s");

    if let Some(n) = options.n {
        assert_eq!(status, 0);
        assert_eq!(stdout, format!("{}\n", fib(n)).into_bytes());
        println!("checked             the output is fib({n}) modulo 2^64");
    }
    if let Some(path) = &options.expect {
        assert_eq!(status, 0);
        assert_eq!(stdout, std::fs::read(path).expect("can't read the expected output"));
        println!("checked             the output equals {path}");
    }

    let mut prove_seconds = 0.0;
    let mut verify_seconds = 0.0;
    let mut proof_bytes = 0;
    if options.prove != "none" {
        let (pk, vk) = client.setup(GUEST);
        println!("guest verifying key {}", vk.bytes32());
        let request = client.prove(&pk, stdin);
        let request = match options.prove.as_str() {
            "core" => request.core(),
            "compressed" => request.compressed(),
            "groth16" => request.groth16(),
            "plonk" => request.plonk(),
            other => panic!("unknown proof kind {other}"),
        };
        let start = Instant::now();
        let proof = request.run().expect("proving failed");
        prove_seconds = start.elapsed().as_secs_f64();
        proof_bytes = proof.bytes().map(|bytes| bytes.len()).unwrap_or(0);

        let start = Instant::now();
        client.verify(&proof, &vk).expect("the proof does not verify");
        verify_seconds = start.elapsed().as_secs_f64();
        assert_eq!(proof.public_values.as_slice(), values.as_slice());

        println!("proof kind          {}", options.prove);
        println!("proving time        {prove_seconds:.1} s");
        println!("verified            yes, in {verify_seconds:.2} s, with the public values above");
        if let Some(path) = &options.save {
            proof.save(path).expect("can't save the proof");
            let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
            println!("saved               {path}  ({size} bytes)");
            proof_bytes = size as usize;
        }
    }
    println!(
        "DATA,{},{},{},{},{:.2},{},{:.1},{:.2},{}",
        options.n.map_or(String::from("-"), |n| n.to_string()),
        instructions,
        cycles,
        status,
        execute_seconds,
        options.prove,
        prove_seconds,
        verify_seconds,
        proof_bytes
    );
}
