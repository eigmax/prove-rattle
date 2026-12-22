//! Runs an x86-64 Linux executable on the emulator and commits what it did.
//!
//! Inputs: the executable's bytes, then the bytes of its standard input.
//!
//! Public values, in order: SHA-256 of the executable, SHA-256 of the input, the exit status as
//! a `u32`, the number of x86 instructions as a `u64`, and the bytes of standard output.
//!
//! The guest panics, so no proof exists, unless the executable ends with `exit` or `exit_group`.

#![no_std]
#![no_main]
zkm_zkvm::entrypoint!(main);

extern crate alloc;
use alloc::vec::Vec;
use sha2::{Digest, Sha256};
use x86emu::Exit;

pub fn main() {
    let elf = zkm_zkvm::io::read_vec();
    let input = zkm_zkvm::io::read_vec();
    let out = x86emu::run(&elf, &input, u64::MAX);
    let Exit::Code(status) = out.exit else {
        panic!("the executable did not exit: {:?}", out.exit);
    };
    let elf_hash: [u8; 32] = Sha256::digest(&elf).into();
    let input_hash: [u8; 32] = Sha256::digest(&input).into();
    let stdout: Vec<u8> = out.stdout;
    zkm_zkvm::io::commit(&elf_hash);
    zkm_zkvm::io::commit(&input_hash);
    zkm_zkvm::io::commit(&(status as u32));
    zkm_zkvm::io::commit(&out.insns);
    zkm_zkvm::io::commit(&stdout);
}
