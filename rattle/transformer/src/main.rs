//! Greedy decoding with a decoder-only transformer, in integer arithmetic.
//!
//! Standard input is a model file, the number of prompt tokens and the number of tokens to
//! generate as two 32-bit words, and the prompt tokens as 16-bit words (`model.rs` has the
//! layout). Standard output is the generated tokens as 16-bit words, least significant byte
//! first.
//!
//! It exits with 0, with 1 if a read or a write fails, or with 2 if the input is not of that
//! form.

mod model;
mod tables;

use std::io;

const INPUT: u32 = 0;
const OUTPUT: u32 = 1;
const CALL_FAILED: u8 = 1;
const FIRST_READ: usize = 1 << 16;

fn main() -> u8 {
    let mut input: Vec<u8> = Vec::new();
    let mut filled: usize = 0;
    loop {
        if filled == input.len() {
            let size = input.len() * 2 + FIRST_READ;
            input.resize(size, 0);
        }
        let Ok(count) = io::read(INPUT, &mut input[filled..]) else {
            return CALL_FAILED;
        };
        if count == 0 {
            break;
        }
        filled += count;
    }
    let mut output: Vec<u8> = Vec::new();
    let status = model::run(&input[..filled], &mut output);
    let mut waiting = &output[..];
    while waiting.len() > 0 {
        let Ok(count) = io::write(OUTPUT, waiting) else {
            return CALL_FAILED;
        };
        waiting = &waiting[count..];
    }
    status
}
