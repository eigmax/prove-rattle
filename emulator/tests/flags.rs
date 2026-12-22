//! Runs one generated program on the emulator and on the processor, and compares what it wrote.
//!
//! The program applies each of `add`, `or`, `and`, `sub`, `xor`, `cmp` and `test` to pairs of
//! values at each operand width, and after each records every condition in three ways (`setcc`,
//! a conditional jump that directly follows, and one after another instruction), the result, a
//! condition after the operation directly follows an `add`, and the carry as `adc`, `inc` and a
//! shift that follow see it. These are the paths on which the
//! emulator leaves flags pending, drops them, or joins a comparison with its jump.

mod common;
use x86emu::{run, Exit};

/// The first opcode byte of each operation at 16, 32 and 64 bits; the 8-bit one is one less.
const OPERATIONS: [u8; 7] = [0x01, 0x09, 0x21, 0x29, 0x31, 0x39, 0x85];

const VALUES: [u64; 15] = [
    0,
    1,
    2,
    0x7F,
    0x80,
    0xFF,
    0x7FFF,
    0x8000,
    0xFFFF,
    0x7FFF_FFFF,
    0x8000_0000,
    0xFFFF_FFFF,
    0x7FFF_FFFF_FFFF_FFFF,
    0x8000_0000_0000_0000,
    0xFFFF_FFFF_FFFF_FFFF,
];

struct Program {
    code: Vec<u8>,
    /// The bytes that the program has stored so far.
    stored: usize,
}

impl Program {
    fn emit(&mut self, bytes: &[u8]) {
        self.code.extend_from_slice(bytes);
    }

    /// `mov rax, a; mov rcx, b`, then the operation.
    fn operate(&mut self, operation: u8, width: usize, a: u64, b: u64) {
        self.emit(&[0x48, 0xB8]);
        self.emit(&a.to_le_bytes());
        self.emit(&[0x48, 0xB9]);
        self.emit(&b.to_le_bytes());
        self.apply(operation, width);
    }

    /// The operation on `rax` (or its low part) and `rcx`.
    fn apply(&mut self, operation: u8, width: usize) {
        match width {
            1 => self.emit(&[operation - 1, 0xC8]),
            2 => self.emit(&[0x66, operation, 0xC8]),
            4 => self.emit(&[operation, 0xC8]),
            _ => self.emit(&[0x48, operation, 0xC8]),
        }
    }

    /// `lea rbx, [rbx + count]`, which keeps the flags.
    fn advance(&mut self, count: u8) {
        self.emit(&[0x48, 0x8D, 0x5B, count]);
        self.stored += count as usize;
    }

    /// `mov [rbx], rax`.
    fn store_result(&mut self) {
        self.emit(&[0x48, 0x89, 0x03]);
        self.advance(8);
    }

    /// A jump on `condition` over `mov byte ptr [rbx], 0; jmp` to `mov byte ptr [rbx], 1`.
    fn store_jump(&mut self, condition: u8) {
        self.emit(&[0x70 + condition, 0x05, 0xC6, 0x03, 0x00, 0xEB, 0x03, 0xC6, 0x03, 0x01]);
        self.advance(1);
    }
}

fn program() -> (Vec<u8>, usize) {
    let mut it = Program { code: Vec::new(), stored: 0 };
    let buffer_at = it.code.len() + 2;
    it.emit(&[0x48, 0xBB, 0, 0, 0, 0, 0, 0, 0, 0]);
    let mut seed = 1u32;
    for &operation in &OPERATIONS {
        for width in [1, 2, 4, 8] {
            for _ in 0..40 {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                let a = VALUES[(seed >> 16) as usize % 15];
                let b = VALUES[(seed >> 24) as usize % 15];
                for condition in 0..16u8 {
                    it.operate(operation, width, a, b);
                    it.emit(&[0x0F, 0x90 + condition, 0x03]);
                    it.advance(1);
                    it.operate(operation, width, a, b);
                    it.store_jump(condition);
                    it.operate(operation, width, a, b);
                    it.emit(&[0x48, 0x89, 0xC2]);
                    it.store_jump(condition);
                }
                it.operate(operation, width, a, b);
                it.store_result();
                it.operate(0x01, 8, a, b);
                it.apply(operation, width);
                it.emit(&[0x0F, 0x9E, 0x03]);
                it.advance(1);
                it.operate(operation, width, a, b);
                it.emit(&[0x48, 0x11, 0xC8]);
                it.store_result();
                it.operate(operation, width, a, b);
                it.emit(&[0x48, 0xFF, 0xC0, 0x0F, 0x92, 0x03]);
                it.advance(1);
                it.operate(operation, width, a, b);
                it.emit(&[0x48, 0xC1, 0xE0, 0x00, 0x0F, 0x97, 0x03]);
                it.advance(1);
            }
        }
    }
    let stored = it.stored;
    it.emit(&[0xB8, 1, 0, 0, 0, 0xBF, 1, 0, 0, 0, 0x48, 0xBE]);
    let written_at = it.code.len();
    it.emit(&[0; 8]);
    it.emit(&[0x48, 0xBA]);
    it.emit(&(stored as u64).to_le_bytes());
    it.emit(&[0x0F, 0x05]);
    it.emit(&common::EXIT_7);
    let buffer = common::data(it.code.len()).to_le_bytes();
    it.code[buffer_at..buffer_at + 8].copy_from_slice(&buffer);
    it.code[written_at..written_at + 8].copy_from_slice(&buffer);
    (common::executable(&it.code, &[], stored + 16), stored)
}

#[test]
fn every_condition_is_recorded() {
    let (program, stored) = program();
    let out = run(&program, b"", u64::MAX);
    assert_eq!(out.exit, Exit::Code(7));
    assert_eq!(out.stdout.len(), stored);
}

#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
fn flags_agree_with_the_processor() {
    let (program, _) = program();
    let emulated = run(&program, b"", u64::MAX);
    let native = common::on_the_processor("flags", &program);
    assert_eq!(native.status.code(), Some(7));
    let differs = emulated.stdout.iter().zip(&native.stdout).position(|(a, b)| a != b);
    assert_eq!(differs, None, "the first byte that differs");
    assert_eq!(emulated.stdout.len(), native.stdout.len());
}
