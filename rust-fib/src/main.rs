//! The Fibonacci program of `rattle/fib`, written in Rust and compiled for the zkVM itself.
//!
//! Input: the bytes of a decimal `n` below 2^32, with or without a line end.
//!
//! Public values, in order: `n` as a `u32`, then the bytes that the Rattle program writes to
//! standard output, which are fib(n) modulo 2^64 in decimal and a line end.
//!
//! The guest panics, so no proof exists, if the input is not such a number.

#![no_std]
#![no_main]
zkm_zkvm::entrypoint!(main);

extern crate alloc;
use alloc::vec::Vec;

fn parse(input: &[u8]) -> Option<u32> {
    let digits = input.strip_suffix(b"\n").unwrap_or(input);
    if digits.is_empty() {
        return None;
    }
    let mut n = 0u32;
    for &byte in digits {
        if !byte.is_ascii_digit() {
            return None;
        }
        n = n.checked_mul(10)?.checked_add((byte - b'0') as u32)?;
    }
    Some(n)
}

fn fib(n: u32) -> u64 {
    let (mut a, mut b) = (0u64, 1u64);
    let mut i = 0u32;
    while i < n {
        let next = a.wrapping_add(b);
        a = b;
        b = next;
        i += 1;
    }
    a
}

fn print(mut value: u64) -> Vec<u8> {
    let mut digits = Vec::new();
    loop {
        digits.push(b'0' + (value % 10) as u8);
        value /= 10;
        if value == 0 {
            break;
        }
    }
    digits.reverse();
    digits.push(b'\n');
    digits
}

pub fn main() {
    let input = zkm_zkvm::io::read_vec();
    let n = parse(&input).expect("the input is not a decimal number below 2^32");
    let output = print(fib(n));
    zkm_zkvm::io::commit(&n);
    zkm_zkvm::io::commit(&output);
}
