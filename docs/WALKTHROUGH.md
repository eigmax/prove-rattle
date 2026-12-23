# Walkthrough: from Rattle source to a verified proof

Every command below was run; the output shown is the real output, trimmed. Paths are relative to
this repository, or to a clone of Rattle where the step says so.

Versions: Rattle `3237c1496` ("Initial release"); Ziren main `2cfde11b5` (CPU) and `ee571871a`
(GPU); Ziren guest toolchain `20260917`; Rust `nightly-2026-08-15` for the Rattle bootstrap.

## 1. Build the Rattle toolchain

Rattle has no prebuilt compiler: it is bootstrapped from source. The build needs Rust
`nightly-2026-08-15` with the `x86_64-unknown-linux-musl` target, on x86-64 Linux.

```sh
git clone --depth 1 https://github.com/anthropics/rattle        # 875 MB
cd rattle/rattle
CARGO_BUILD_JOBS=16 JOBS=10 ./bootstrap.sh
```

```text
Stage 0
...
Stage 5
Stages 4 and 5 are equal. The compiler is build/rattle, and no theorem covers it.
f33002fbf311d44a0c1d4df229dbcbed5bdb06e401a992fb12f615fdc35747e0  build/rattle
```

| stage | built by | result | wall time (16 cores, 10 jobs) | size |
|---|---|---|---|---|
| 0 | Cargo | AnTT, the proof checker | 10 min | 61 MB |
| 1 | AnTT | `build/stage1/bootstrap`: a compiler without the prover, baseline code generator only | 78 min | 111 MB |
| 2 | stage 1 | the full compiler | 29 min | 134 MB |
| 3 | stage 2 | a dev build | 6 min | 109 MB |
| 4 | stage 3 | an O3 build | 2 min | 112 MB |
| 5 | stage 4 | an O3 build, equal to stage 4 byte for byte | 1 min | 112 MB |

Total 2 h 6 min, under a 64 GB memory cap; the build directory is 7.4 GB. The Fibonacci
executable in this repository needs only stage 1.

## 2. The Fibonacci program in Rattle

[rattle/fib/src/main.rt](../rattle/fib/src/main.rt), in Rattle's Rust dialect. The core:

```rust
/// The `n`th Fibonacci number modulo 2^64, with `fib(0) = 0` and `fib(1) = 1`.
fn fib(n: u32) -> u64 {
    let mut a: u64 = 0;
    let mut b: u64 = 1;
    let mut i: u32 = 0;
    while i < n {
        let next = a.wrapping_add(b);
        a = b;
        b = next;
        i += 1;
    }
    a
}
```

`main` reads standard input to its end with `std::io::read`, parses a decimal number below 2^32
(a final newline is allowed), and writes `fib(n)` in decimal with `std::io::write`. Exit status:
0, 1 if a read or write fails, 2 if the input is not such a number.

**Contracts.** The program declares none, and `BUILD.bazel` says `proved = False`. It was built
with no proofs (`link --unproved`). A proved build needs the full compiler (stage 2 or later), the
proofs of the standard library crates below the program, and contracts for `main`'s input and
output (the Rattle examples `tests/programs/cat` and `examples/zlib` show the form); that was
not done here.

## 3. Compile it to an x86-64 executable

[rattle/build-fib.sh](../rattle/build-fib.sh) copies the crate into the Rattle tree and runs the
bootstrap's own build steps (`interface`, `codegen-interface`, `object`, then `link --unproved`)
for the crates `core`, `os`, `access`, `global`, `alloc`, `heap`, `std` and `fib`:

```sh
rattle/build-fib.sh ../rattle ../rattle/rattle/build/stage1/bootstrap /tmp/fib-out
```

```text
  core
  os
  access
  global
  alloc
  heap
  std
  fib
81387c455e8eaa6237977bc6d3389e61cce1aede319eb4898e5a79d65c6b2745  /tmp/fib-out/fib
```

It took 154 s on 16 cores (most of it is the standard library, compiled by the slow stage-1
compiler). The result is 99,696 bytes, a
static position-independent ELF with 17,493 instructions, not stripped. It is not checked in: copy `/tmp/fib-out/fib` to `rattle/fib/fib` for the
commands of sections 4 to 8 (git ignores it), or use `rattle/fib/fib-o3`, the default of the host.

The loop of `fib::fib` as the baseline generator wrote it (`objdump -d -M intel`); every local
lives in the stack frame, `wrapping_add` is a call, and `i += 1` carries an overflow check:

```text
7c7c: mov  rax,QWORD PTR [rbp-0x40]        ; i
7c80: cmp  rax,QWORD PTR [rbp-0x18]        ; n
7c84: setb al
7c87: movzx eax,al
7c8a: mov  QWORD PTR [rbp-0x48],rax
7c8e: mov  rax,QWORD PTR [rbp-0x48]
7c92: cmp  rax,0x0
7c96: je   7d1f
7c9c: mov  rdi,QWORD PTR [rbp-0x30]        ; a
7ca0: mov  rsi,QWORD PTR [rbp-0x38]        ; b
7ca4: call 7680 <core::num::unsigned::arithmetic::impl-u64::wrapping_add>
7ca9: mov  QWORD PTR [rbp-0x50],rax        ; next
7cad: mov  rax,QWORD PTR [rbp-0x38]
7cb1: mov  QWORD PTR [rbp-0x58],rax
7cb5: mov  rax,QWORD PTR [rbp-0x58]
7cb9: mov  QWORD PTR [rbp-0x30],rax        ; a = b
7cbd: mov  rax,QWORD PTR [rbp-0x50]
7cc1: mov  QWORD PTR [rbp-0x38],rax        ; b = next
7cc5: mov  eax,0x1
7cca: xor  rax,0xffffffffffffffff
7cce: mov  eax,eax
7cd0: mov  QWORD PTR [rbp-0x60],rax        ; u32::MAX - 1
7cd4: mov  rax,QWORD PTR [rbp-0x40]
7cd8: cmp  rax,QWORD PTR [rbp-0x60]
7cdc: seta al
7cdf: movzx eax,al
7ce2: mov  QWORD PTR [rbp-0x68],rax
7ce6: mov  rax,QWORD PTR [rbp-0x68]
7cea: cmp  rax,0x0
7cee: je   7d0e
7cf4: ...  call core::panicking::failed_operator_at ; ud2
7d0e: mov  rax,QWORD PTR [rbp-0x40]
7d12: add  rax,0x1
7d16: mov  QWORD PTR [rbp-0x40],rax        ; i += 1
7d1a: jmp  7d24
7d24: jmp  7c7c
```

One iteration is 52 x86 instructions (measured: (52,097,348 − 94,320) / 1,000,000 = 52.0),
including the body of `wrapping_add`.

## 4. Run it natively

```sh
for n in 0 1 10 93 94 1000 x; do echo $n | rattle/fib/fib; echo "status $?"; done
```

```text
0
status 0
1
status 0
55
status 0
12200160415121876738
status 0
1293530146158671551
status 0
817770325994397771
status 0
status 2
```

`fib(93)` is the last value below 2^64; from `n = 94` on the result is reduced modulo 2^64.

## 5. The emulator

[emulator/](../emulator) is a `no_std` Rust crate, `x86emu`, with one entry point:

```rust
pub fn run(elf: &[u8], input: &[u8], limit: u64) -> Outcome
```

It loads a static x86-64 ELF (also position-independent ones), builds the initial stack (one
argument, no environment, an auxiliary vector), and interprets instructions until the program
exits. It is written for a 32-bit guest: 64-bit registers as pairs of words in memory, flags as
separate booleans, no host calls.

- **Memory:** one flat 512 MiB region: the image, then anonymous mappings handed out upward,
  then a 1 MiB stack at the top. Untouched pages cost nothing in the zkVM.
- **Instructions:** the integer forms that the Rattle baseline generator and runtime emit: `mov`
  in all widths, `movzx`/`movsx`/`movsxd`, `lea`, the ALU group, `test`, `cmp`, shifts and
  rotates, `imul`, 32- and 64-bit `mul`/`div`/`idiv`, `cdq`/`cqo`, `push`/`pop`, `call`/`ret`,
  `jmp`, `jcc`, `setcc`, `cmovcc`, `xchg`, `cmpxchg`, `xadd`, `bsf`/`bsr`, `popcnt`/`lzcnt`/`tzcnt`,
  `bswap`, `syscall`, `ud2`, `int3`, `nop`/`endbr64`; scalar SSE2 moves, conversions, compares and
  arithmetic; and the few VEX forms the runtime uses (`vzeroupper`, `rorx`, `vfmadd231ss/sd`,
  `vmovups`/`vmovdqa`, `vpcmpeqq`, `vmovmskpd`, `vpbroadcastq`). 8-bit `mul`/`div` and everything
  else end the run with `Exit::Unsupported`.
- **Decoding:** the common forms are decoded once per code address into a table and executed
  from it; the rest go through a slower full decoder.
- **System calls:** see the list in the README. `clock_gettime` returns the instruction count,
  `getrandom` a constant, so a run is a function of the executable and the input only.

Tests ([emulator/tests/fib.rs](../emulator/tests/fib.rs)) run the checked-in executable on the
emulator and, on an x86-64 Linux host, beside the processor, and compare output and exit status:

```sh
cargo test --release -p x86emu
```

```text
test the_limit_stops_a_run ... ok
test bad_input_exits_with_two ... ok
test emulated_output_is_the_fibonacci_number ... ok
test emulated_run_agrees_with_the_processor ... ok
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s
```

The emulator outside the zkVM:

```sh
echo 100000 | cargo run --release -p x86emu --example x86run -- rattle/fib/fib
```

```text
2754320626097736315
[x86emu] exit=Code(0) instructions=5297047 system calls=8 mapped bytes=0 unknown system calls=[]
```

During development the same comparison (output, exit status) was made on a Rattle `hello`
program, on the zlib decoder from Rattle's examples (valid and invalid streams up to 100 KB of
output), and on three small C programs built with gcc; all agreed with native runs.

## 6. The Ziren guest

[guest/src/main.rs](../guest/src/main.rs) reads two byte strings (the executable, its standard
input), calls `x86emu::run`, panics unless the run ended with an exit status, and commits:

1. SHA-256 of the executable (32 bytes),
2. SHA-256 of the input (32 bytes),
3. the exit status (`u32`),
4. the number of x86 instructions executed (`u64`),
5. the bytes of standard output.

The guest is the same for every x86-64 program, so one verifying key covers all of them; the
program is identified by its hash in the public values.

## 7. Execute in the Ziren executor

> The figures in this section were measured with the first version of the emulator. With the
> emulator as it is now, the same baseline executable runs 394.4 M cycles at n = 100,000
> (73.3 per x86 instruction) and the O3 build 7.79 M (35.3 per instruction in the loop); see
> [Cost reductions](../README.md#cost-reductions).

```sh
cargo run --release -p prove-rattle -- --elf rattle/fib/fib --n 10
```

```text
x86-64 executable   sha256 81387c455e8eaa6237977bc6d3389e61cce1aede319eb4898e5a79d65c6b2745
standard input      sha256 917df3320d778ddbaa5c5c7742bc4046bf803c36ed2b050f30844ed206783469  (3 bytes)
exit status         0
standard output     "55\n"
x86 instructions    95141
zkVM cycles         16214023  (170.4 per x86 instruction)
executor time       0.26 s
checked             the output is fib(10) modulo 2^64
```

The host recomputes both hashes and, with `--n`, computes `fib(n)` itself and compares.

| n | x86 instructions | Ziren cycles | cycles per x86 instruction | executor time |
|---|---|---|---|---|
| 0 | 94,320 | 16,087,023 | 170.6 | 0.28 s |
| 10 | 95,141 | 16,214,023 | 170.4 | 0.29 s |
| 100 | 101,626 | 17,179,494 | 169.0 | 0.39 s |
| 1,000 | 148,539 | 24,137,143 | 162.5 | 0.46 s |
| 10,000 | 616,934 | 93,604,495 | 151.7 | 0.51 s |
| 100,000 | 5,297,047 | 787,700,680 | 148.7 | 2.21 s |
| 1,000,000 | 52,097,348 | 7,728,545,026 | 148.3 | 22.34 s |

![cycles against instructions](figures/cycles-vs-instructions.svg)

*Figure 2. Ziren cycles against x86 instructions executed, for n from 0 to 1,000,000 (both axes
logarithmic). The line is the least-squares fit.*

Fit: **cycles = 2.11 M + 148.3 × x86 instructions**. The fixed 2.1 M cycles are the ELF load, the decode table for the 17,493 instructions of the image, and SHA-256 of the executable; the start-up of the Rattle runtime (94,320 x86 instructions before and after `main`) costs another 14 M.

![cycles per instruction by program](figures/cycles-per-instruction.svg)

*Figure 3. Ziren cycles per x86 instruction for each program that was run on the emulator.*

| program | built by | x86 instructions | Ziren cycles | cycles per x86 instruction |
|---|---|---|---|---|
| fib n=0 | Rattle baseline | 94,320 | 16,087,023 | 170.6 |
| fib n=100000 | Rattle baseline | 5,297,047 | 787,700,680 | 148.7 |
| hello | Rattle baseline | 152,808 | 27,011,732 | 176.8 |
| zlib 17 B | Rattle baseline | 816,989 | 133,238,100 | 163.1 |
| zlib 2.8 KB | Rattle baseline | 6,962,933 | 1,098,662,965 | 157.8 |
| zlib 11.7 KB | Rattle baseline | 22,263,136 | 3,512,453,298 | 157.8 |
| C crc -O2 | gcc | 479,903 | 74,680,196 | 155.6 |
| C mix -O0 | gcc | 206,643 | 36,613,265 | 177.2 |
| C mix -O2 | gcc | 138,541 | 21,080,379 | 152.2 |

## 8. Prove and verify

> The proving times in this section are for the first version of the emulator. With the
> emulator as it is now, one GPU proves n = 100,000 in 15.8 s for the baseline build and 1.9 s
> for the O3 build, and n = 1,000,000 of the O3 build in 4.0 s; see the
> [README](../README.md#rattle-on-the-emulator-and-rust-for-the-zkvm).

### CPU

```sh
ZKM_PROVER=cpu cargo run --release -p prove-rattle -- --elf rattle/fib/fib --n 10 --prove compressed
```

```text
x86-64 executable   sha256 81387c455e8eaa6237977bc6d3389e61cce1aede319eb4898e5a79d65c6b2745
standard input      sha256 917df3320d778ddbaa5c5c7742bc4046bf803c36ed2b050f30844ed206783469  (3 bytes)
exit status         0
standard output     "55\n"
x86 instructions    95141
zkVM cycles         16214023  (170.4 per x86 instruction)
executor time       0.26 s
checked             the output is fib(10) modulo 2^64
proof kind          compressed
proving time        461.6 s
verified            yes, in 0.02 s, with the public values above
saved               fib10-compressed.bin  (270590 bytes)
```

The host calls `client.verify(&proof, &vk)` and then compares the proof's public values with the
ones the executor returned. A compressed proof is one constant-size STARK proof; a core proof is
the list of shard proofs before recursion.

A first attempt (a core proof of `hello`) was killed by the kernel when it reached a 64 GB memory
cap: with default options the CPU prover proves several shards at once. Under that cap,
`SHARD_BATCH_SIZE=1 TRACE_GEN_WORKERS=1 RECORDS_AND_TRACES_CHANNEL_CAPACITY=1` completes
(slower); the timings below use default options and a larger cap.

The CPU and GPU times side by side (24 CPU cores; one GPU):

| n | cycles | CPU core | CPU compressed | GPU core | GPU compressed | core proof (GPU) | compressed proof |
|---|---|---|---|---|---|---|---|
| 0 | 16.1 M |  |  |  | 2.5 s |  | 270.6 kB |
| 10 | 16.2 M | 170 s | 461.6 s | 4.6 s | 2.1 s | 8.8 MB | 270.6 kB |
| 100 | 17.2 M |  |  |  | 2.2 s |  | 270.6 kB |
| 1,000 | 24.1 M | 209.1 s |  | 2.8 s | 2.6 s | 11.6 MB | 270.6 kB |
| 10,000 | 93.6 M | 559.9 s |  | 5.8 s | 5 s | 34.0 MB | 270.6 kB |
| 100,000 | 787.7 M |  |  | 32.7 s | 31.1 s | 251.5 MB | 270.6 kB |
| 1,000,000 | 7,728.5 M |  |  |  | 293.2 s |  | 270.6 kB |

fit, one GPU, compressed: 1.6 s + 3.77 s per 100 M cycles

Times are the fastest warm run for each n (all runs are in [data/proofs.csv](../data/proofs.csv)); an empty cell was not measured. The first proof after the GPU prover starts took 15.7 to 18.1 s for n = 10. The CPU prover was running on the same machine during the GPU runs, so the small GPU times vary between 2.1 and 5.2 s. Verification of a compressed proof takes 0.02 to 0.08 s; a core proof of n = 100,000 (251.5 MB) takes 5.2 s.

### One GPU

```sh
ZKM_PROVER=cuda cargo run --release -p prove-rattle -- --elf rattle/fib/fib --n 100000 --prove compressed
```

The Ziren GPU prover on one RTX 5090 (32 GB), with the host built against the Ziren commit the
prover was built from (`ee571871a`; change the three `rev` lines in `host/Cargo.toml` and
`guest/Cargo.toml`). The prover reserved 31.2 GiB of the card's memory for its pool, and
reported no allocation failure.

```text
x86-64 executable   sha256 81387c455e8eaa6237977bc6d3389e61cce1aede319eb4898e5a79d65c6b2745
standard input      sha256 b80500a01f984c764f1a3b486622d0ef7cc5b13fa9bd57ec9015113eaf875597  (7 bytes)
exit status         0
standard output     "2754320626097736315\n"
x86 instructions    5297047
zkVM cycles         787700680  (148.7 per x86 instruction)
executor time       2.04 s
checked             the output is fib(100000) modulo 2^64
proof kind          compressed
proving time        31.1 s
verified            yes, in 0.04 s, with the public values above
saved               r11-n100000-compressed.bin  (270607 bytes)
```

All GPU runs, with the first run after each prover start, are in [data/proofs.csv](../data/proofs.csv). n = 1,000,000 is 7.73 G cycles and 52 M x86 instructions: 293.2 s on one GPU.

"Proving time" is the wall time of `client.prove(..).run()` on the host: it includes sending the
input, proving, and receiving the proof. The first proof after the prover starts also builds the
keys and the recursion programs.

![proving time against cycles](figures/proving-time-vs-cycles.svg)

*Figure 4. Proving time against Ziren cycles (both axes logarithmic): compressed proofs on 24 CPU
cores and on one GPU (warm runs).*

### Groth16 / PLONK

`--prove groth16` and `--prove plonk` wrap the compressed proof for on-chain verification. They
need Ziren's circuit artifacts (a download of about 14 GB on first use). They were not run here.

## 9. Reproduce from a fresh clone

```sh
git clone https://github.com/eigmax/prove-rattle && cd prove-rattle
. ~/.zkm-toolchain/env
cargo test --release -p x86emu
ZKM_PROVER=cpu cargo run --release -p prove-rattle -- --n 10 --prove compressed
python3 scripts/plot.py          # redraw docs/figures from data/
```

A fresh clone was built and run this way (tests, execution and a CPU core proof of n = 10 with verification); `rattle/build-fib.sh` on a Rattle checkout reproduced the executable bit for bit (same SHA-256).

## Profiling the emulator

The guest's cycles by function, and the x86 instructions by form and by function of the executable:

```sh
CARGO_PROFILE_RELEASE_DEBUG=line-tables-only cargo run --release -p prove-rattle --bin profile -- --elf rattle/fib/fib --n 100000 n100000
echo 100000 | cargo run --release -p x86emu --example x86profile -- rattle/fib/fib n100000
python3 scripts/profile.py        # the tables, and docs/figures/emulator-cost.svg
```

The first command needs the guest built with line tables, which the environment variable asks
for; its output for n = 0 and n = 100,000 is [data/profile-guest.csv](../data/profile-guest.csv), and
the second command's is [data/profile-x86.csv](../data/profile-x86.csv).

## The dev and O3 builds, and the Rust guest

The dev build and `rattle/fib/fib-o3` come from the full compiler (`build/rattle` after
the bootstrap), which compiles the program and the library from source:

```sh
rattle/build-fib-optimized.sh ~/src/rattle-checkout ~/src/rattle-checkout/rattle/build/rattle /tmp/out o3    # or dev
sha256sum /tmp/out/fib rattle/fib/fib-o3
cargo run --release -p prove-rattle -- --elf rattle/fib/fib-o3 --n 100000
```

```
x86 instructions    200689
zkVM cycles         7793018  (38.8 per x86 instruction)
```

The same program in Rust, compiled for the zkVM with no emulator, is `rust-fib`:

```sh
cargo run --release -p prove-rattle --bin rust-fib -- --n 100000
ZKM_PROVER=cpu cargo run --release -p prove-rattle --bin rust-fib -- --n 10 --prove core
```

```
zkVM cycles         1008320
```

The cycles of every step of the emulator's changes are in [data/steps.csv](../data/steps.csv);
`python3 scripts/tables.py` prints the tables of the README from the data.
