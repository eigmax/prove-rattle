//! Counts the x86 instructions of a run by decoded form, by first opcode byte for the forms that
//! the general decoder runs, and by function of the executable's symbol table.
//!
//! ```text
//! cargo run --release -p x86emu --example x86profile -- EXECUTABLE LABEL < INPUT
//! ```
//!
//! It prints lines of `LABEL,kind,name,instructions`, where `kind` is `form`, `opcode` or
//! `function`.

use std::collections::BTreeMap;
use std::io::Read;

/// The functions of the symbol table, as (address, name), sorted by address.
fn functions(elf: &[u8]) -> Vec<(u64, String)> {
    let u16_at = |o: usize| u16::from_le_bytes(elf[o..o + 2].try_into().unwrap()) as usize;
    let u32_at = |o: usize| u32::from_le_bytes(elf[o..o + 4].try_into().unwrap()) as usize;
    let u64_at = |o: usize| u64::from_le_bytes(elf[o..o + 8].try_into().unwrap());
    let (shoff, shentsize, shnum) = (u64_at(0x28) as usize, u16_at(0x3A), u16_at(0x3C));
    let mut out = Vec::new();
    for i in 0..shnum {
        let sh = shoff + i * shentsize;
        if u32_at(sh + 4) != 2 {
            continue;
        }
        let (offset, size, link) = (u64_at(sh + 0x18) as usize, u64_at(sh + 0x20) as usize, u32_at(sh + 0x28));
        let strings = u64_at(shoff + link * shentsize + 0x18) as usize;
        for sym in (offset..offset + size).step_by(24) {
            if elf[sym + 4] & 15 != 2 {
                continue;
            }
            let name = strings + u32_at(sym);
            let end = name + elf[name..].iter().position(|&b| b == 0).unwrap();
            out.push((u64_at(sym + 8), String::from_utf8_lossy(&elf[name..end]).into_owned()));
        }
    }
    out.sort();
    out
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let elf = std::fs::read(&args[1]).expect("can't read the executable");
    let label = &args[2];
    let mut input = Vec::new();
    std::io::stdin().read_to_end(&mut input).unwrap();

    let mut forms = [0u64; 256];
    let mut opcodes: BTreeMap<String, u64> = BTreeMap::new();
    let mut addresses: BTreeMap<u64, u64> = BTreeMap::new();
    let out = x86emu::run_observed(&elf, &input, u64::MAX, |rip, form, head| {
        forms[form as usize] += 1;
        *addresses.entry(rip).or_default() += 1;
        if form == 0 {
            let bytes = head.to_le_bytes();
            let mut i = 0;
            while i < 3 && matches!(bytes[i], 0x66 | 0xF2 | 0xF3 | 0xF0 | 0x2E | 0x3E | 0x40..=0x4F) {
                i += 1;
            }
            let name = if bytes[i] == 0x0F {
                format!("0f {:02x}", bytes[(i + 1).min(3)])
            } else {
                format!("{:02x}", bytes[i])
            };
            *opcodes.entry(name).or_default() += 1;
        }
    });
    assert!(matches!(out.exit, x86emu::Exit::Code(_)), "the run ended with {:?}", out.exit);

    for (form, count) in forms.iter().enumerate().filter(|(_, count)| **count > 0) {
        println!("{label},form,{},{count}", x86emu::form_name(form as u8));
    }
    for (name, count) in &opcodes {
        println!("{label},opcode,{name},{count}");
    }
    let symbols = functions(&elf);
    let base = addresses.keys().next().map_or(0, |first| first & !0x3F_FFFF);
    let mut by_function: BTreeMap<String, u64> = BTreeMap::new();
    for (address, count) in &addresses {
        let at = address - base;
        let i = symbols.partition_point(|(start, _)| *start <= at);
        let name = if i == 0 { "?".to_string() } else { symbols[i - 1].1.clone() };
        *by_function.entry(name).or_default() += count;
    }
    for (name, count) in &by_function {
        println!("{label},function,{name},{count}");
    }
}
