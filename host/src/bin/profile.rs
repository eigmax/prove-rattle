//! Counts the Ziren cycles of a run by the function of the guest that spends them.
//!
//! ```text
//! profile [--elf PATH] [--n N | --input FILE] LABEL
//! ```
//!
//! It prints lines of `LABEL,cycles,function,inlined into`. The guest must carry line tables:
//! build with `CARGO_PROFILE_RELEASE_DEBUG=line-tables-only`. A cycle belongs to the innermost
//! function at its address, also when the compiler inlined that function.

use std::collections::HashMap;
use zkm_core_executor::{Executor, Program};
use zkm_sdk::include_elf;
use zkm_pcs::ZKMCoreOpts;

const GUEST: &[u8] = include_elf!("rattle-x86-guest");
const DEFAULT_ELF: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../rattle/fib/fib-o3");

fn main() {
    let mut elf = DEFAULT_ELF.to_string();
    let mut input = Vec::new();
    let mut label = String::from("run");
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--elf" => elf = args.next().expect("--elf needs a path"),
            "--n" => input = format!("{}\n", args.next().expect("--n needs a number")).into_bytes(),
            "--input" => input = std::fs::read(args.next().expect("--input needs a path")).expect("can't read the input"),
            _ => label = flag,
        }
    }
    let program = std::fs::read(&elf).expect("can't read the x86-64 executable");

    let mut executor = Executor::new(Program::from(GUEST).unwrap(), ZKMCoreOpts::default());
    executor.write_vecs(&[program, input]);
    let mut counts: HashMap<u32, u64> = HashMap::new();
    loop {
        let (records, done) = executor.execute_record(false).expect("the guest failed");
        for record in &records {
            for event in &record.cpu_events {
                *counts.entry(event.pc).or_default() += 1;
            }
        }
        if done {
            break;
        }
    }

    let path = std::env::temp_dir().join(format!("prove-rattle-guest-{}", std::process::id()));
    std::fs::write(&path, GUEST).expect("can't write the guest");
    let loader = addr2line::Loader::new(&path).expect("can't read the guest's line tables");
    if let Ok(path) = std::env::var("PROFILE_ADDRESSES") {
        let mut lines: Vec<String> = counts.iter().map(|(pc, count)| format!("{pc:08x},{count}")).collect();
        lines.sort();
        std::fs::write(path, lines.join("\n") + "\n").expect("can't write the addresses");
    }
    let mut by_function: HashMap<(String, String), u64> = HashMap::new();
    for (pc, count) in counts {
        let mut names = Vec::new();
        if let Ok(mut frames) = loader.find_frames(pc as u64) {
            while let Ok(Some(frame)) = frames.next() {
                let name = frame.function.and_then(|f| f.demangle().ok().map(|n| n.into_owned()));
                names.push(name.unwrap_or_else(|| "?".to_string()));
            }
        }
        if names.is_empty() {
            names.push(loader.find_symbol(pc as u64).map_or("?".to_string(), |s| {
                addr2line::demangle_auto(s.into(), None).into_owned()
            }));
        }
        let outer = names.last().cloned().unwrap_or_default();
        *by_function.entry((names[0].clone(), outer)).or_default() += count;
    }
    std::fs::remove_file(&path).ok();
    let mut lines: Vec<_> = by_function.into_iter().collect();
    lines.sort_by(|a, b| b.1.cmp(&a.1));
    for ((function, outer), cycles) in lines {
        println!("{label},{cycles},\"{function}\",\"{outer}\"");
    }
}
