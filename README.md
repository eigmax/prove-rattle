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
It reads `n` in decimal from standard input and prints `fib(n) mod 2^64`. Three builds of it are
checked in: `rattle/fib/fib` (the baseline code generator), `rattle/fib/fib-dev` and
`rattle/fib/fib-o3`.

For n = 100,000 the first version of this repository ran 787.7 M Ziren cycles. The O3 build on
the emulator as it is now runs 7.7 M, and the same program written in Rust for the zkVM runs
1.0 M. [Cost reductions](#cost-reductions) has each step, and
[Rattle on the emulator and Rust for the zkVM](#rattle-on-the-emulator-and-rust-for-the-zkvm) the
comparison.

**Every step, with the command and its output, is in [docs/WALKTHROUGH.md](docs/WALKTHROUGH.md).**
All numbers are in [data/](data), the figures are drawn from them by
[scripts/plot.py](scripts/plot.py), and trimmed logs of the runs are in [logs/](logs).

## What a proof says

For the proof of `n = 10` with the O3 build (public values as printed by the host after
verification):

| public value | value |
|---|---|
| SHA-256 of the x86-64 executable | `92b96760feac6a9737f28a7c9a65bc50480ea5427acda0fe68d2954905b10d9f` (`rattle/fib/fib-o3`) |
| SHA-256 of standard input | `917df3320d778ddbaa5c5c7742bc4046bf803c36ed2b050f30844ed206783469` (`"10\n"`) |
| exit status | `0` |
| x86 instructions executed | `406` |
| standard output | `"55\n"` |

The statement: *the emulator in this repository, given the executable with that hash and an input
with that hash, ran it until it called `exit`, after that many instructions, with that status and
that output.* The verifier needs the proof, these values, and the verifying key of the guest.
With Ziren `2cfde11b5` the guest's verifying key is
`0x007ed4286d149460be0701804c9dfb04fb942965fd097d3e9509ee4a1f9a9235`; it is the same for every
x86-64 program, which the public values name by hash. It changes with every change of the
emulator.

What it does **not** say:

- It says nothing about the Rattle source. The checked-in executables were built with
  `--unproved` (the baseline one by the stage-1 compiler of the Rattle bootstrap, the other two
  by the full compiler): no contract was checked by the Rattle toolchain, and the program
  declares none. Rattle's own theorem (a run of the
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
cargo run --release -p prove-rattle -- --elf rattle/fib/fib-o3 --n 100000    # the O3 build
cargo run --release -p prove-rattle --bin rust-fib -- --n 100000             # the Rust guest
```

`--prove` takes `none`, `core`, `compressed`, `groth16` or `plonk`; `--elf PATH --input FILE` runs
another executable; `--save FILE` chooses where the proof is written (default `proof.bin`).

## Measurements of the first version

This section and the next measure the baseline build on the emulator as first published. The
numbers now are in [Cost reductions](#cost-reductions).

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

*Figure 4. Ziren cycles per x86 instruction in the Fibonacci loop of the baseline build, by part
of the first version of the emulator.*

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

Ziren cycles for n = 100,000 in the executor, for the three builds, after each change of the
emulator. "Per x86 instruction" is the difference between n = 100,000 and n = 0, so it is the
cost in the loop.

| emulator | baseline build | per x86 instruction | dev build | per x86 instruction | O3 build | per x86 instruction |
|---|---|---|---|---|---|---|
| first version | 787.7 M | 148.3 | 79.3 M | 131.2 | 34.9 M | 172.0 |
| 32-bit pc and countdown | 585.8 M | 110.0 | 56.4 M | 93.0 | 27.1 M | 132.7 |
| one memory range check | 553.2 M | 103.9 | 56.4 M | 93.0 | 27.2 M | 133.6 |
| code is read-only | 585.6 M | 110.0 | 59.5 M | 98.2 | 27.9 M | 136.9 |
| pending flags | 590.8 M | 111.0 | 60.6 M | 100.0 | 27.7 M | 135.8 |
| register forms, dropped flags, cmp with jcc | 551.1 M | 103.3 | 45.4 M | 74.7 | 18.2 M | 88.3 |
| one function per form | 442.7 M | 82.7 | 39.7 M | 65.2 | 9.5 M | 44.8 |
| small inner loop | 393.0 M | 73.3 | 21.7 M | 35.2 | 7.8 M | 36.1 |
| form index not zeroed | 392.9 M | 73.3 | 21.7 M | 35.2 | 7.7 M | 36.1 |

The builds:

| build | x86 instructions, n = 0 | per iteration | n = 100,000 |
|---|---|---|---|
| baseline | 94,320 | 52.0 | 5,297,047 |
| dev | 402 | 6.0 | 601,025 |
| o3 | 324 | 2.0 | 200,689 |

**Code generator.** `rattle/fib/fib` is the output of the baseline generator, which keeps every
value on the stack: 52 instructions per iteration. The full compiler's default (dev) generator
allocates registers and inlines, and writes 6 instructions per iteration; with every pass (`-O3`)
the loop is unrolled, 8 instructions for 4 iterations:

```
4ab8: add    rax,rcx
4abb: add    rcx,rax
4abe: add    rax,rcx
4ac1: add    rcx,rax
4ac4: add    r8,0x4
4ac8: add    r9,0xfffffffffffffffc
4acc: cmp    r9,0x4
4ad0: ja     4ab8
```

Start-up falls from 94,320 instructions to 324, since these builds leave out the runtime's
start-up tables. Both executables are built by
[rattle/build-fib-optimized.sh](rattle/build-fib-optimized.sh); two builds of each gave the same
bytes. They needed five more instructions in the emulator: `vxorps`/`vpxor`, `vpshufd`, `vmovsd`
and `mulx`.

**Emulator.** The rows of the table, in order:

1. *32-bit pc and countdown.* The loop kept a 64-bit `rip` and instruction count, and copied the
   decoded form of each instruction. It now keeps a 32-bit offset in the code and a 32-bit
   countdown.
2. *One memory range check.* All of the program's memory is one block, so an access checks one
   32-bit offset.
3. *Code is read-only.* The emulator decodes each address once, but the image was writable, so a
   program that changed its own code would have run the old form. A write below the first
   writable segment now faults, and so does a jump out of the executable segment, as on the
   processor. This costs cycles (a check on every write) and is what makes the next steps
   valid.
4. *Pending flags.* An add, sub, cmp, and, or, xor or test records its operands; the flags are
   computed when something reads them. Alone this gains nothing.
5. *Register forms, dropped flags, cmp with jcc.* When an address is first decoded, the
   instruction after it is decoded too. Operations between registers of 4 or 8 bytes get forms
   that read no operand width; an operation whose flags the next instruction overwrites records
   none; `cmp` or `test` followed by a conditional jump becomes one form that counts as two
   instructions.
6. *One function per form.* A decoded form holds the function that runs it, with one function
   for each operation and condition, in place of one large match.
7. *Small inner loop.* The call of that function sits in a loop of 15 guest instructions.
8. *Form index not zeroed.* The index of forms is fresh memory, which the zkVM starts at zero.

A run of the O3 build for n = 0 is 324 x86 instructions and 458 k cycles: loading and hashing
the executable and decoding each instruction on its first visit, not the instructions.

**What was checked.** All three builds are `--unproved`: the Rattle compiler checked no contract
of the program or of the library. A proved build needs the library's proofs checked first, which
this repository does not do. After every change above, the emulator's tests passed
([emulator/tests](emulator/tests)); where the machine is x86-64 Linux they compare with the
processor:

- the three Fibonacci executables give the same output and exit status as on the processor, and
  an instruction count that differs from the single-stepped processor's by the same start-up
  amount for every input;
- a generated program applies seven operations at four widths to 40 pairs of values each and
  records every condition after each, through `setcc`, through a jump that follows directly and
  through a jump after another instruction, and the carry as `adc`, `inc` and a shift see it:
  75,040 recorded bytes, equal to the processor's;
- five hand-assembled executables that write their code or a read-only segment, or jump into
  their data, are stopped by the emulator and by the processor;
- a run with an observer on every instruction does the same as a plain run.

## Rattle on the emulator and Rust for the zkVM

[rust-fib](rust-fib/src/main.rs) is the same program written in Rust and compiled for the zkVM:
it reads the same decimal input, runs the same loop and commits the same output bytes. No
emulator is involved.

| n | Rattle baseline, first emulator | Rattle O3, first emulator | Rattle O3, emulator now | Rust | baseline / Rust | O3 now / Rust |
|---|---|---|---|---|---|---|
| 0 | 16,087,023 | 485,597 | 457,661 | 4,071 | 3,952 | 112.4 |
| 10 | 16,214,023 | 512,596 | 488,492 | 4,409 | 3,677 | 110.8 |
| 100 | 17,179,494 | 618,513 | 638,904 | 9,260 | 1,855 | 69.0 |
| 1,000 | 24,137,143 | 927,477 | 698,335 | 18,080 | 1,335 | 38.6 |
| 10,000 | 93,604,495 | 4,025,674 | 1,342,071 | 108,509 | 863 | 12.4 |
| 100,000 | 787,700,680 | 34,941,727 | 7,686,695 | 1,008,320 | 781 | 7.6 |
| 1,000,000 | 7,728,545,026 | 344,094,687 | 71,140,274 | 10,008,549 | 772 | 7.1 |

![cycles of the variants](docs/figures/rattle-vs-rust.svg)

*Figure 5. Ziren cycles against n (logarithmic axes) for the Rust guest and three Rattle
variants.*

Per iteration, the O3 build runs 2.0 x86 instructions at 35.3 Ziren cycles each, 70.5 cycles.
The Rust guest runs 10 MIPS instructions, since its 64-bit values take two registers each:

```
227f4: move  $21, $3
227f8: addu  $3, $5, $3
227fc: move  $18, $4
22800: addu  $4, $6, $4
22804: addiu $2, $2, -0x1
22808: sltu  $1, $3, $5
2280c: move  $5, $21
22810: move  $6, $18
22814: bnez  $2, 0x227f4
22818: addu  $4, $4, $1
```

For n = 0 the Rust guest runs 4,071 cycles and the Rattle O3 build 457,661.

Proving time, with every proof verified by the host (all runs are in
[data/proofs.csv](data/proofs.csv), rows `fib-o3`, `fib-baseline` and `rust-fib`):

| program | n | cycles | one GPU, compressed | 24 CPU cores, core | 24 CPU cores, compressed |
|---|---|---|---|---|---|
| Rattle baseline build, first emulator | 10 | 16.2 M | 2.1 s | 170 s | 461.6 s |
| Rattle O3 build, emulator now | 10 | 0.49 M | 1.4 s | 40.0 s | 298.6 s |
| Rust | 10 | 4,409 | 1.1 s | 14.4 s |  |
| Rattle baseline build, first emulator | 10,000 | 93.6 M | 5 s | 559.9 s | 1022.2 s |
| Rattle O3 build, emulator now | 10,000 | 1.34 M | 1.4 s |  |  |
| Rattle baseline build, first emulator | 100,000 | 787.7 M | 31.1 s |  |  |
| Rattle baseline build, emulator now | 100,000 | 392.9 M | 15.8 s |  |  |
| Rattle O3 build, emulator now | 100,000 | 7.69 M | 1.9 s |  |  |
| Rattle baseline build, first emulator | 1,000,000 | 7,728.5 M | 293.2 s |  |  |
| Rattle O3 build, emulator now | 1,000,000 | 71.1 M | 4.0 s |  |  |
| Rust | 1,000,000 | 10.0 M | 1.3 s |  |  |

GPU times are the fastest warm run; an empty cell was not measured. Below about 20 M cycles the
time is the prover's fixed cost, so the Rust guest's 7 times fewer cycles for n = 1,000,000 are
3 times less proving time, and for small n almost none. The compressed proof is 270.5 to 270.6 kB
for every program.

**What each proof attests.** The Rust proof says: *this MIPS program ran on this input and
committed these values.* The MIPS program comes from the Rust source through rustc and LLVM,
which are not verified, so what the proof says about the source rests on trusting that compiler.
The Rattle proof says: *these x86-64 bytes ran on this input, exited with this status and wrote
this output.* The bytes come from the Rattle compiler, whose code generators are proved against
its model of x86 and Linux; that proof covers a build that checks its contracts and ends in a
verdict, and these builds are `--unproved`, so here it covers nothing yet. The Rattle route also
trusts the emulator in this repository, which is tested and not verified, and rustc for the
emulator itself. Today the Rust route trusts less code and costs 7 times fewer cycles. The
Rattle route is worth its cost only for a program whose contracts were checked.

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
- The cost: 35 to 73 Ziren cycles per x86 instruction, and about 0.45 M cycles to load, hash and
  decode an executable of 68 kB. A baseline build executes 94 thousand instructions of runtime
  start-up before `main`.
- An executable must have one executable segment, not writable, and its read-only segments below
  its writable ones, as the Rattle linker lays them out. Others are refused.

## Other routes

What a look at the Rattle sources (commit `3237c1496`) says about the alternatives (the full study, with
sources and estimates, is in [docs/ALTERNATIVES.md](docs/ALTERNATIVES.md)):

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
