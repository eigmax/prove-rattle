# prove-rattle

Zero-knowledge proofs of the execution of [Rattle](https://github.com/anthropics/rattle) programs,
made with the [Ziren](https://github.com/ProjectZKM/Ziren) zkVM.

Rattle is a Rust-like language whose programs carry machine-checked contracts and whose compiler
emits x86-64 Linux executables. Ziren proves runs of MIPS32 programs. This repository connects the
two: a small x86-64 user-mode emulator runs inside the Ziren guest, so the proof is about the
**exact x86-64 executable that the Rattle compiler wrote**.

![pipeline](docs/figures/pipeline.svg)

*Figure 1. From Rattle source to a verified proof. Blue: artifacts that the statement names by
their bytes or hash. Green: what Ziren proves. Yellow: what is trusted.*

The example is a Fibonacci program written in Rattle ([rattle/fib/src/main.rt](rattle/fib/src/main.rt)).
It reads `n` in decimal from standard input and prints `fib(n) mod 2^64`.

**Every step, with the command and its output, is in [docs/WALKTHROUGH.md](docs/WALKTHROUGH.md).**
All numbers are in [data/](data), the figures are drawn from them by
[scripts/plot.py](scripts/plot.py), and trimmed logs of the runs are in [logs/](logs).

## What a proof says

For the proof of `n = 10` (public values as printed by the host after verification):

| public value | value |
|---|---|
| SHA-256 of the x86-64 executable | `81387c455e8eaa6237977bc6d3389e61cce1aede319eb4898e5a79d65c6b2745` (`rattle/fib/fib`) |
| SHA-256 of standard input | `917df3320d778ddbaa5c5c7742bc4046bf803c36ed2b050f30844ed206783469` (`"10\n"`) |
| exit status | `0` |
| x86 instructions executed | `95141` |
| standard output | `"55\n"` |

The statement: *the emulator in this repository, given the executable with that hash and an input
with that hash, ran it until it called `exit`, after that many instructions, with that status and
that output.* The verifier needs the proof, these values, and the verifying key of the guest.
With Ziren `2cfde11b5` the guest's verifying key is
`0x00ea795247694a6568bb7e4dbe6822db389f5c555b069f5f897f8d94b8d69f30`; it is the same for every
x86-64 program, which the public values name by hash.

What it does **not** say:

- It says nothing about the Rattle source. The checked-in executable was built with
  `--unproved` by the stage-1 compiler of the Rattle bootstrap: its contracts were **not** checked
  by the Rattle toolchain, and the program declares none. Rattle's own theorem (a run of the
  executable on its x86 and Linux model matches a run of the source's MIR) applies only to a
  build that ends in a verdict.
- The emulator is new, unaudited code. It is trusted to behave as x86-64 and Linux do for the
  instructions and system calls it implements. It was tested against the processor only on the
  programs listed in the walkthrough.
- An instruction or a memory access that the emulator does not support makes the guest panic, so
  no proof exists; it cannot produce a proof of a wrong result by that path. System calls it does
  not know return `ENOSYS`.
- Ziren's circuits and verifier are trusted as usual.

## Quick start

Requirements: Rust (rustup), the Ziren guest toolchain release `20260917` ([installation](https://github.com/ProjectZKM/Ziren/blob/main/docs/src/introduction/installation.md)),
and for a CPU proof with default options more than 64 GB of memory (see the walkthrough for options that need less).

```sh
git clone https://github.com/eigmax/prove-rattle && cd prove-rattle
. ~/.zkm-toolchain/env
cargo test --release -p x86emu                                  # emulator against the processor
cargo run --release -p prove-rattle -- --n 10                   # execute in the zkVM, no proof
ZKM_PROVER=cpu cargo run --release -p prove-rattle -- --n 10 --prove compressed
ZKM_PROVER=cuda cargo run --release -p prove-rattle -- --n 100000 --prove compressed   # one GPU
```

`--prove` takes `none`, `core`, `compressed`, `groth16` or `plonk`; `--elf PATH --input FILE` runs
another executable; `--save FILE` chooses where the proof is written (default `proof.bin`).

## Measurements

Ziren main at `2cfde11b5` for the CPU runs, `ee571871a` (two commits earlier, the commit the GPU
prover was built from) for the GPU runs. CPU: 24 cores of an x86-64 server, default prover
options. GPU: the Ziren GPU prover on one RTX 5090. Every proof was verified by the host and its
public values compared with the executor's.

| n | x86 instructions | Ziren cycles | cycles per x86 instruction | executor time |
|---|---|---|---|---|
| 0 | 94,320 | 16,087,023 | 170.6 | 0.28 s |
| 10 | 95,141 | 16,214,023 | 170.4 | 0.29 s |
| 100 | 101,626 | 17,179,494 | 169.0 | 0.39 s |
| 1,000 | 148,539 | 24,137,143 | 162.5 | 0.46 s |
| 10,000 | 616,934 | 93,604,495 | 151.7 | 0.51 s |
| 100,000 | 5,297,047 | 787,700,680 | 148.7 | 2.21 s |
| 1,000,000 | 52,097,348 | 7,728,545,026 | 148.3 | 22.34 s |

fit: cycles = 2,105,594 + 148.3 x instructions

![cycles against instructions](docs/figures/cycles-vs-instructions.svg)

*Figure 2. Ziren cycles against x86 instructions for n from 0 to 1,000,000 (logarithmic axes), with the fit.*

Proving time and proof size:

| n | cycles | CPU core | CPU compressed | GPU core | GPU compressed | core proof (GPU) | compressed proof |
|---|---|---|---|---|---|---|---|
| 0 | 16.1 M |  |  |  | 2.5 s |  | 270.6 kB |
| 10 | 16.2 M | 170 s | 461.6 s | 4.6 s | 2.1 s | 8.8 MB | 270.6 kB |
| 100 | 17.2 M |  |  |  | 2.2 s |  | 270.6 kB |
| 1,000 | 24.1 M | 209.1 s |  | 2.8 s | 2.6 s | 11.6 MB | 270.6 kB |
| 10,000 | 93.6 M | 559.9 s | 1022.2 s | 5.8 s | 5 s | 34.0 MB | 270.6 kB |
| 100,000 | 787.7 M |  |  | 32.7 s | 31.1 s | 251.5 MB | 270.6 kB |
| 1,000,000 | 7,728.5 M |  |  |  | 293.2 s |  | 270.6 kB |

fit, one GPU, compressed: 1.6 s + 3.77 s per 100 M cycles

Times are the fastest warm run for each n (all runs are in [data/proofs.csv](data/proofs.csv)); an empty cell was not measured. The first proof after the GPU prover starts took 15.7 to 18.1 s for n = 10. The CPU prover was running on the same machine during the GPU runs, so the small GPU times vary between 2.1 and 5.2 s. Verification of a compressed proof takes 0.02 to 0.08 s; a core proof of n = 100,000 (251.5 MB) takes 5.2 s.

![proving time against cycles](docs/figures/proving-time-vs-cycles.svg)

*Figure 3. Proving time of a compressed proof against Ziren cycles (logarithmic axes), on 24 CPU cores and on one GPU.*

## Where the cycles go

A profile of the guest (`profile`, in [host/src/bin/profile.rs](host/src/bin/profile.rs)) counts the
Ziren cycles at each address of the guest and names the function there, also when it was inlined.
The table is the difference between the runs of n = 100,000 and n = 0, so it is the cost of the
Fibonacci loop alone: 5,202,727 x86 instructions.

| part of the emulator | cycles per x86 instruction | share |
|---|---|---|
| instruction loop: counters, look-up of the decoded form, dispatch | 58.0 | 38.9% |
| operands of a decoded form | 22.1 | 14.8% |
| guest memory: address check and access | 22.1 | 14.8% |
| register access by operand width | 17.6 | 11.8% |
| 64-bit address arithmetic | 10.1 | 6.8% |
| effective address | 8.7 | 5.9% |
| flags and conditions | 5.3 | 3.6% |
| arithmetic and logic | 4.0 | 2.7% |
| loading the executable, SHA-256, commit, start and end of the guest | 1.0 | 0.6% |
| total | 148.9 | 100% |

![cost by part of the emulator](docs/figures/emulator-cost.svg)

*Figure 4. Ziren cycles per x86 instruction in the Fibonacci loop, by part of the emulator.*

The emulator already decodes each address once, so decoding is not in the table. Two thirds of the
cost is bookkeeping around an instruction: the loop that counts it, finds its decoded form and
dispatches (39%), and operand, register and address handling that is generic in the operand width
(39% together). Flags are 3.6%.

On the x86 side (`x86profile`, an example of the emulator), 99.9% of the instructions have a
decoded form; `mov` between a register and memory is 56% of them. The baseline code generator
keeps every value on the stack: one iteration of the loop is 35 instructions in `fib::fib` and 17
in a call of `wrapping_add`. Of the 94,320 instructions before and after the loop, 89,909 are in
the runtime's `_table_*` start-up functions.

Both profiles: `python3 scripts/profile.py`, from [data/profile-guest.csv](data/profile-guest.csv)
and [data/profile-x86.csv](data/profile-x86.csv).

No Groth16 or PLONK wrap was made (it needs a circuit download of about 14 GB); `--prove groth16` is how to make one.

## Cost reductions

Each row is one change, measured in the Ziren executor. The loop columns are the difference
between n = 100,000 and n = 0.

| step | x86 instructions, n = 0 | x86 instructions per iteration | x86 instructions, n = 100,000 | Ziren cycles, n = 100,000 | cycles per x86 instruction in the loop | cycles, n = 0 |
|---|---|---|---|---|---|---|
| baseline generator | 94,320 | 52.0 | 5,297,047 | 787,700,680 | 148.3 | 16.09 M |
| dev generator | 402 | 6.0 | 601,025 | 79,284,186 | 131.2 | 0.49 M |
| every pass (-O3) | 324 | 2.0 | 200,689 | 34,941,727 | 172.0 | 0.49 M |

**Code generator.** `rattle/fib/fib` is the output of the baseline generator, which keeps every
value on the stack: 52 instructions per iteration. The full compiler's default (dev) generator
allocates registers and inlines, and writes 6 instructions per iteration; with every pass (`-O3`)
the loop is unrolled to 2 per iteration. Start-up falls from 94,320 instructions to 324, since
these builds leave out the runtime's start-up tables. Both executables are checked in
(`rattle/fib/fib-dev`, `rattle/fib/fib-o3`, built by
[rattle/build-fib-optimized.sh](rattle/build-fib-optimized.sh); two builds of each gave the same
bytes). They needed five more instructions in the emulator: `vxorps`/`vpxor`, `vpshufd`,
`vmovsd` and `mulx`.

All three builds are `--unproved`: the compiler checked no contract of the program or of the
library. A proved build needs the library's proofs checked first, which this repository does not
do. What is checked here is that the emulator agrees with the processor on each of the three
executables: the same output and exit status, and an instruction count that differs from the
single-stepped processor's by the same start-up amount for every input
([emulator/tests/fib.rs](emulator/tests/fib.rs)).

## Limits

- Of the dev and O3 generators' output only the Fibonacci program was run. Other programs may use
  instructions (AVX2 among them) that the emulator does not implement.
- One thread, no signals, no files other than standard input, output and error, no SIMD beyond the
  scalar SSE2 and the few AVX forms that the runtime uses.
- System calls: `read`, `write`, `readv`, `writev`, `preadv2`, `pwritev2`, `mmap` (anonymous),
  `munmap` (addresses are not reused), `mremap`, `madvise`, `rt_sigaction`, `rt_sigprocmask`,
  `sched_yield`, `getrlimit`, `sysinfo`, `futex`, `clock_gettime` (a counter of instructions),
  `getrandom` (a constant), `exit`, `exit_group`.
- Memory: one 512 MiB address space for the image, the heap and a 1 MiB stack.
- The cost is high: about 150 Ziren cycles per x86 instruction, and a Rattle program executes
  94 thousand instructions of runtime start-up before `main`.

## Other routes

What a look at the Rattle sources (commit `3237c1496`) says about the alternatives:

- **A MIPS (zkVM) backend in the Rattle compiler.** The MIR semantics is parametric in the target
  (32-bit and system-call-free targets are modelled), but the compiler's code is x86-64 only. An
  unverified port could retarget the baseline assembler (about 45 instruction forms) and the
  runtime's system-call layer; the proof would then cost a few cycles per source operation
  instead of about 150 per x86 instruction. Extending Rattle's backend theorem to the new target
  is a large proof effort.
- **A MIR interpreter in the guest.** The only MIR interpreter is written in Rattle itself
  (`rattle interpret`); there is none in Rust, and it is not proved to agree with the semantics.
- **Translating the x86-64 executable to MIPS ahead of time**, or compiling the Rust dialect of a
  Rattle program with rustc: cheaper per instruction, but the translator joins the trusted parts
  and every program gets its own verifying key; the rustc route does not prove the artifact that
  Rattle verified.
- Proving the Rattle *compiler* or its proof checker in the zkVM would need the same emulator at
  a much larger scale (the compiler is a 110 MB executable that uses AVX2); not attempted.

## License

Apache-2.0. See [NOTICE](NOTICE) for the origin of the checked-in executable.
