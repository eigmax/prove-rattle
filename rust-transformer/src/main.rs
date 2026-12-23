//! The integer transformer of `rattle/transformer`, compiled by rustc for the zkVM itself.
//!
//! `model.rs` and `tables.rs` are the files of the Rattle program, not copies of them.
//!
//! Input: the bytes that the Rattle program reads from standard input.
//!
//! Public values, in order: SHA-256 of the input, the status that the Rattle program would exit
//! with as a `u32`, and the bytes that it would write to standard output.

#![no_main]
zkm_zkvm::entrypoint!(main);

#[path = "../../rattle/transformer/src/model.rs"]
mod model;
#[path = "../../rattle/transformer/src/tables.rs"]
mod tables;

use sha2::{Digest, Sha256};

pub fn main() {
    let input = zkm_zkvm::io::read_vec();
    let mut output: Vec<u8> = Vec::new();
    let status = model::run(&input, &mut output);
    let input_hash: [u8; 32] = Sha256::digest(&input).into();
    zkm_zkvm::io::commit(&input_hash);
    zkm_zkvm::io::commit(&(status as u32));
    zkm_zkvm::io::commit(&output);
}
