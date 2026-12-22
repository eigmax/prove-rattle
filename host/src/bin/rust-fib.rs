//! Executes, proves and verifies the Fibonacci program written in Rust for the zkVM (`rust-fib`),
//! for comparison with the Rattle program on the emulator.
//!
//! ```text
//! rust-fib --n N [--prove none|core|compressed|groth16|plonk] [--save PROOF]
//! ```

use std::time::Instant;
use zkm_sdk::{include_elf, utils, HashableKey, ProverClient, ZKMStdin};

const GUEST: &[u8] = include_elf!("rust-fib-guest");

struct Options {
    n: u32,
    prove: String,
    save: Option<String>,
}

fn options() -> Options {
    let mut it = Options { n: 10, prove: "none".to_string(), save: Some("proof.bin".to_string()) };
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        let value = args.next().unwrap_or_else(|| panic!("{flag} needs a value"));
        match flag.as_str() {
            "--n" => it.n = value.parse().expect("--n takes a number below 2^32"),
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

fn main() {
    utils::setup_logger();
    let options = options();
    let mut stdin = ZKMStdin::new();
    stdin.write_vec(format!("{}\n", options.n).into_bytes());

    let client = ProverClient::new();
    let start = Instant::now();
    let (mut values, report) = client.execute(GUEST, &stdin).run().expect("the guest failed");
    let execute_seconds = start.elapsed().as_secs_f64();
    let cycles = report.total_instruction_count();

    let n = values.read::<u32>();
    let output = values.read::<Vec<u8>>();
    assert_eq!(n, options.n);
    assert_eq!(output, format!("{}\n", fib(n)).into_bytes());
    println!("n                   {n}");
    println!("output              {:?}", String::from_utf8_lossy(&output));
    println!("checked             the output is fib({n}) modulo 2^64");
    println!("zkVM cycles         {cycles}");
    println!("executor time       {execute_seconds:.2} s");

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
        options.n,
        0,
        cycles,
        0,
        execute_seconds,
        options.prove,
        prove_seconds,
        verify_seconds,
        proof_bytes
    );
}
