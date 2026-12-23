# Other routes to a proof of a Rattle program

This repository proves a run of a Rattle program by running its x86-64 Linux executable in an
emulator that is the Ziren guest. This note studies five other routes against the Rattle sources
at commit `3237c1496` of [anthropics/rattle](https://github.com/anthropics/rattle). Paths are
relative to `rattle/` in that repository. Line counts are `wc -l` over `*.rt` (code, with its
inline contracts and tests) and `*.antt` (specifications and proofs).

Numbers marked *measured* come from this repository or from the commands in the last section.
Everything else is an estimate from reading the sources, and no route below was built.

None of the routes changes a Ziren circuit, the recursion programs or the wrap verifying key. They
differ only in the guest program, and so in the guest verifying key.

## Summary

Cycles are Ziren cycles for one iteration of the Fibonacci loop (`rattle/fib/src/main.rt` here:
two 64-bit additions and a counter).

| route | cycles per iteration | guest verifying keys | trusted parts added to Ziren | effort |
|---|---|---|---|---|
| x86-64 emulator, baseline generator (today) | 3,810 measured (52 instructions at 73.3) | one for every program | the emulator | done |
| x86-64 emulator, `-O3` (today) | 70.5 measured (2 instructions at 35.3) | one for every program | the emulator | done |
| 1a. MIPS backend, baseline generator, unverified | 100 to 200 | one per program | the new backend, the Rattle front end | 4 to 8 person-months |
| 1b. MIPS backend with register allocation, unverified | 10 to 30 | one per program | the new backend, the Rattle front end | 12 to 24 person-months |
| 1c. MIPS backend with Rattle's theorem | 10 to 200 | one per program | a model of Ziren's MIPS in AnTT | several person-years |
| 2. MIR interpreter in the guest | 2,000 to 5,000 | one for every program | the interpreter | 3 to 6 person-months |
| 3. x86-64 to MIPS translation ahead of time | 20 to 40 | one per program | the translator | 3 to 5 person-months |
| 4. rustc on the Rust dialect | 10.0 measured | one per program | rustc, a shim for Rattle's library | days per program |
| 5. the proof checker in the guest | not applicable | one | none | out of reach today |

Recommendation: keep the emulator with `-O3` executables. It is the only route with one verifying
key that attests the executable which Rattle's theorem is about, and after the emulator work its
loop cost is about 7 times that of a Rust guest (10 to 16 times on the transformer). If a larger gain is needed, route 3 is the
shortest: it keeps the same executable as the statement's subject and costs months. A MIPS backend
pays off only if it is taken up in Rattle itself, since an unverified one gives up the theorem
that is the reason to use Rattle.

## What the compiler is

The compiler is written in Rattle and is bootstrapped from the proof checker AnTT. Its parts
(`compiler/`), in lines of `.rt` / `.antt`:

| part | folder | lines |
|---|---|---|
| parsing and macros | `syntax` | 25,569 / 0 |
| names, types, traits, borrows | `resolve`, `types`, `typeck`, `traits`, `borrowck`, `elaborate` | 214,101 / 0 |
| lowering to MIR | `lower` | 14,530 / 67,117 |
| MIR and its file format | `mir`, `encoding` | 8,276 / 10,158 |
| proving (contracts to AnTT goals) | `proving` | 221,259 / 36,384 |
| the MIR interpreter | `interpreter` | 13,748 / 4,031 |
| the backend | `backend` | 489,703 / 1,864,392 |
| command line and driver | `cli`, `driver` | 37,099 / 0 |

The backend (`compiler/backend/README.md`) has three code generators with "one ABI, one linker and
one theorem (`codegen/specs/Program.antt`)":

| part | folder under `compiler/backend` | lines |
|---|---|---|
| baseline generator: one pass, every value in the frame, one shared copy of generic code | `codegen/baseline` | 28,730 / 108,161 |
| dev generator: specializes, inlines, allocates registers | `codegen/quick` | 53,333 / 345,889 |
| `-O3`: MIR to two IRs (Mid and Low), then bytes | `codegen/optimizing` | 256,981 / 661,243 |
| MIR to MIR passes | `passes` | 82,369 / 347,223 |
| layouts, tables, foreign calls | `abi` | 19,745 / 72,574 |
| x86-64 instructions, encoder, assembler, processor model | `x86` | 4,424 / 24,901 |
| start code, system calls, threads | `runtime` | 2,815 / 19,437 |
| linker, ELF object | `link`, `object` | 11,071 / 12,742 |
| the theorem from MIR to the executable | `refinement` | 19 / 148,972 |

The theorem (`compiler/backend/refinement/README.md`) says that every fair run of the executable
is a fair run of its MIR on "our model of x86-64 and Linux", with the same system calls in the
same order. `docs/REFERENCE.md` line 44: `x86_64-linux` "is the only target so far".

## 1. A MIPS32 backend in the Rattle compiler

### What is already general

The semantics of MIR takes the target as a parameter. `logic/semantics/language/src/Target.antt`
defines it:

```
pub record Target : Type 0 where
  pub pointer_size : PointerSize        -- bits32 or bits64
  pub pointer_align : ℕ
  pub int_max_align : ℕ
  pub endianness : Endianness
  pub max_atomic_size : ℕ
  pub has_fetch : BinaryOp → (size : ℕ) → Bool
  pub page_size : ℕ
  pub has_system_calls : Bool
  pub has_mapping : Bool
  pub has_threads : Bool
  pub has_thread_locals : Bool
```

So a 32-bit little-endian target with no threads and no page mapping can be stated: `usize` is
`u32` (`unsigned_word`), the address space is `256 ^ 4`, and `has_intrinsic` turns off `map_pages`,
`spawn`, `wait` and `wake`. `logic/semantics/README.md` says of such a target: "A target without
threads is one core with interrupts off" and "Without system calls, a run shows only how it ends,
and a panic's text". The contract tests already use a 32-bit chip
(`logic/contracts/tests/src/Support/Targets.antt`: `little32`, `little64`, `big64`).

The library is written for this. None of `library/core`, `os`, `alloc`, `heap` and `std` carries
`#![targets("x86_64-linux")]`, and `docs/REFERENCE.md` says that without that line a crate's
"goals have to hold for a 32-bit `usize` too". A system call is named in the source
(`#[system_call = "read"]` in `library/std/src/intrinsics.rt`), and "only a backend knows its
number".

The `-O3` generator is general in part. Its Low IR (`codegen/optimizing/ir/low/src`, 111 lines)
is `Inst<O>` and `Term<C>` over an instruction type `O` and a condition type `C`, and
`compiler/lemmas/src/Processor.antt` has a record `Architecture` for "what differs from one
instruction set to another" (flags, address forms, the stack pointer, what a call pushes).
Simplification (`optimizing/passes/simplify`, 127,747 lines, the largest pass) names x86 once.

### What is x86-64 only

- **Every compiler crate.** 246 crate roots under `compiler/` carry
  `#![targets("x86_64-linux")]`. That is about the machine the compiler runs on, and a cross
  compiler could keep it.
- **Layouts.** `compiler/backend/abi/layout/src` states its contracts against the constant
  `x86_64` (`concrete_type x86_64 …`, `max_type_size x86_64`), so sizes and alignments are
  computed for 8-byte pointers. A 32-bit target needs the pointer size as an argument here and in
  every user of a layout.
- **Constants.** The compiler computes constants with the MIR interpreter, whose README lists
  among the runs that never happen "A run on a target other than x86-64".
- **Instructions.** The assembler's `Instruction` (`x86/assembler/src/instruction.rt`) has 42
  forms: `Mov MovAbs Lea LeaWide Load Store ZeroExtend SignExtend Alu Imul Cqo Mul Div Idiv Shift
  ShiftImm Rorx Set Cmov Bits Locked ToXmm FromXmm Float MulAdd Ucomis IntToFloat FloatToInt
  FloatToFloat LoadWide StoreWide EqualWide SignsWide SpreadWide ClearHighHalves Relative
  CallIndirect JumpIndirect Ret Ud2 Syscall Pause`. The dev and `-O3` generators use a second
  type (`x86/inst/src/lib.rt`, 415 lines) with about 45 operation forms, among them the BMI2 forms
  (`Mulx`, `Rorx`, `Andn`, `Pdep`, `Pext`), fused multiply-add and vector forms.
- **`-O3` instruction selection and layout.** `codegen/optimizing/x86` (22,004 lines: `select`
  8,410, `double` 6,866, `layout` 3,779, `target` 2,351) and `emit` (3,889). The Low IR's
  locations are `Gpr`, `Xmm` and 8-byte stack words.
- **The runtime.** `runtime/src` (2,585 lines) is x86-64 assembly written through the assembler:
  `launch.rt` reads the stack limit and total memory (`SYS_GETRLIMIT`, `SYS_SYSINFO`,
  `SYS_RT_SIGPROCMASK`), `thread.rt` (451 lines) and `futex.rt` make threads, `vdso.rt` (309)
  finds the clock, `pages.rt` maps memory.

### The instruction forms on MIPS32

| x86-64 form | MIPS32 for a 32-bit value | for a 64-bit value in two registers |
|---|---|---|
| `Mov`, `MovAbs` | `addu`, or `lui` + `ori` | twice that |
| `Load`, `Store`, `ZeroExtend`, `SignExtend` | `lw` `lbu` `lhu` `lb` `lh` `sw` `sb` `sh` | two loads or stores |
| `Lea` | `sll` + `addu` + `addiu` | not needed: addresses have 32 bits |
| `Alu` add, sub | `addu`, `subu` | 4 instructions with `sltu` for the carry |
| `Alu` and, or, xor | `and`, `or`, `xor` | 2 |
| `Alu` cmp, `Set`, `Relative` on a condition | `slt` / `sltu` + `beq` / `bne`; there are no flags | 3 to 6 |
| `Alu` adc, sbb | `sltu` + `addu` | used only for wide arithmetic |
| `Imul`, `Mul`, `Div`, `Idiv` | `mul`, `mult` / `multu` / `div` / `divu` + `mfhi` / `mflo` | 64-bit product: about 10; 64-bit division: a routine |
| `Shift`, `ShiftImm`, `Rorx` | `sllv` `srlv` `srav`, two shifts and an `or` for a rotate | 6 to 10, with a branch on the count |
| `Cmov` | `movn`, `movz` | 2 |
| `Bits` (count ones, leading and trailing zeros) | `clz`; a short routine for the others | twice that with a branch |
| `Locked` (atomics) | the plain operation, since there is one thread | the same |
| `Float`, `MulAdd`, `Ucomis`, conversions | software floating point: Ziren has no FPU | a routine per operation |
| `LoadWide`, `StoreWide`, `EqualWide`, … (vectors) | split into scalars, as the semantics' README expects of a backend whose registers are narrower | the same |
| `Relative` call and jump, `CallIndirect`, `JumpIndirect`, `Ret` | `jal`, `j`, `jalr`, `jr` | |
| `Ud2` (abort) | a halt with a nonzero exit status | |
| `Syscall` | `syscall` with Ziren's numbers | |

The cost of a 32-bit target is in the second column of results: Rattle programs use `u64` and
`usize` freely, and on MIPS32 each `u64` operation is 2 to 10 instructions. The Rust Fibonacci
guest shows the floor: 10 MIPS instructions per iteration for two 64-bit additions and the
counter (*measured*, 10.0 cycles per iteration).

### Runtime and system calls

| Rattle needs | Ziren has | on a Ziren target |
|---|---|---|
| `write` to standard output | `WRITE` to the public values | maps directly |
| `read` from standard input | hint reads | maps directly; the input is fixed before the run |
| `exit_group` | `HALT` with an exit code | maps directly |
| `report` (a panic's text) | `WRITE` to standard error | maps directly |
| an abort (`ud2`, SIGILL on Linux) | a halt with a nonzero code | maps directly |
| `map_pages`, `unmap_pages`, `remap_pages` | a fixed heap region | `has_mapping = false`; the allocator takes its memory from a static region (`library/arena`, `library/bump` exist) |
| `spawn`, `wait`, `wake` (threads and futexes) | none | `has_threads = false` |
| `clock_gettime`, `nanosleep`, `getrandom` | none | refused |
| files (`openat`, `fstat`, `lseek`, …) | none | refused |

The start code shrinks to setting the stack pointer and calling `main`: the 94,320 instructions
that the baseline build runs before `main` on Linux (*measured*) fill tables and query the kernel,
and a target with no threads and a fixed memory needs little of it.

### Effort and result

**(a) Baseline generator, unverified.** A MIPS32 assembler and encoder (the x86 ones are 3,488
lines), an ELF32 writer and linker changes, a port of `codegen/baseline` in which every 64-bit
value is a pair (its 28,730 lines hold code, contracts and tests together), layouts that take the
pointer size, constants computed for a 32-bit target, and a new start code. Estimate: 4 to 8
person-months for someone new to the code. The output keeps every value in the frame, so the
Fibonacci loop would be about 100 to 200 MIPS instructions per iteration (52 on x86-64, times 2 to
4 for 64-bit values and compare-and-branch). **That is worse than what the emulator does today
with the `-O3` executable (70.5 cycles per iteration).**

**(b) With register allocation, unverified.** Reuses lowering to Mid and the general passes, and
replaces `optimizing/x86` and `emit` (25,893 lines) and the 8-byte-word assumptions of Low.
`optimizing/x86/double` (6,866 lines) already splits 128-bit integers into two registers, which is
the pattern a 64-bit integer needs on MIPS32. Estimate: 12 to 24 person-months. Expected cost: 10
to 30 cycles per iteration, close to rustc's.

**(c) Verified.** The theorem in `codegen/specs/Program.antt` is `link x86_64 limits linux_calls`.
For Ziren it needs a model of Ziren's MIPS32 instructions and system calls in AnTT (the x86 model
with its proofs is `x86/theory`, 9,446 lines), and the proofs redone for the new generator. The
backend's proofs are 1.86 million lines of AnTT, of which `refinement` alone is 148,972. The
natural model is the semantics that Ziren's executor implements and that the formal verification
of Ziren's chips states in Lean; it would be restated in AnTT and compared by hand or by tests.
Estimate: several person-years, and only worth doing inside the Rattle project.

**The statement.** With a MIPS backend the guest is the program itself. The proof says "the MIPS
executable with this verifying key ran on this input and wrote this output". Each program has its
own verifying key, and the verifier has to learn from somewhere that the key belongs to the
program. For (a) and (b) the link from the source to the executable is the unverified compiler,
which is the same trust as a `--unproved` build has today. For (c) it is Rattle's theorem, and the
emulator leaves the trusted parts.

## 2. A MIR interpreter in the guest

**What exists.** `compiler/interpreter` (9,787 lines of `.rt` in `src/`, 13,748 with tests) is
written in Rattle. Its README: "This crate runs a MIR program once, with a seed deciding every
choice that the semantics leaves open", and "The crate is proved safe … It isn't proved to agree
with the semantics. The compiler trusts it to compute constants". `rattle interpret MIR...`
"interpret[s] the crate's main, print[s] its output and write[s] how it ended". There is no MIR
interpreter in Rust.

**The file format.** `rattle mir ROOT` writes a crate's MIR. For the Fibonacci program
(*measured*, 1.4 s for all eight crates): `fib.mir` is 5,261 bytes, `core.mir` 3,246,742,
`std.mir` 2,921,080, and the eight files together 6,444,711 bytes. The interpreter takes all of
them, because generic library code is not copied into the program. A file starts with
`rattle 178810e5606b0129 mir`: a tag of the compiler build, not a version of a documented format.
The encoding is `compiler/mir/src/pack.rt`, `bytes.rt` and `raw.rt` (1,153 lines) and has no
description outside the code. A proved build can write "the MIR that it verified" (`--mir` of the
`verdict` step), which is the file a guest would hash.

**What a Rust interpreter has to implement.** MIR (`compiler/mir/src/body.rt`, `operator.rt`) is a
tree of 17 statement forms (`Assign Store Vector Bulk Call ReadConstant WithStorage WithWitness
Cond Switch Block Loop Exit Return Label Abort Unreachable`), 28 binary and 12 unary operators,
and 28 intrinsics. The work is in what the semantics' README lists:

- a local is a value and memory is bytes, with a layout between them, niches for enums, and
  provenance on every byte of a pointer;
- generic code "takes types, constants and witnesses as arguments", so the interpreter evaluates
  types and layouts while it runs;
- arithmetic has four modes (strict, wrapping, saturating, any NaN);
- the machine picks addresses, and the interpreter fixes one choice.

The Rattle interpreter needs 9,787 lines for this plus the layouts of `backend/abi/layout`. A Rust
port is 3 to 6 person-months, and it tracks a format that changes with the compiler.

**Cost.** A tree-walking interpreter with tagged values and per-byte provenance costs some
hundreds of MIPS instructions per MIR statement. The Fibonacci loop is about 8 statements, so 2,000
to 5,000 cycles per iteration: about 30 to 70 times the emulator with `-O3`. Compiling the Rattle
interpreter itself and running it in the emulator would multiply the two costs.

**What it attests.** MIR is where contracts are proved: the semantics' README calls it "the
language that source is lowered to, proved in and compiled from". So the statement would be "this
MIR, run by this interpreter, wrote this output", and for a proved program the contract applies to
that run with no compiler backend in between. It trades the backend and the emulator for an
interpreter that nothing checks against the semantics. One verifying key covers every program.

Our trial run of `rattle interpret` on the Fibonacci MIR returned exit status 2 (invalid input)
for every input we piped in, so the command appears to give `main` an empty standard input; we did
not measure its speed.

## 3. Translating the executable to MIPS ahead of time

A translator outside the guest would turn each x86-64 instruction into MIPS32 code once, and the
guest would be the translated program with a small runtime for system calls.

- **Expansion.** With the sixteen 64-bit registers in memory or in pairs of MIPS registers, and
  flags computed only where a later instruction reads them, an integer instruction becomes 3 to
  15 MIPS instructions. The emulator spends about 35 cycles per x86 instruction today, so the gain
  is about 2 to 4 times: 20 to 40 cycles per Fibonacci iteration for the `-O3` executable.
- **Indirect jumps.** `ret`, `call` through a register and jump tables (the Low IR's `Table`
  terminator, the baseline generator's thunks) carry x86 addresses. The translation needs a table
  from each x86 instruction address that can be a target to its MIPS address, and a lookup at
  every indirect jump. The emulator already refuses writes to code, so the table is fixed.
- **Soundness.** The verifying key now commits to the translated program. For the statement to
  stay "the x86-64 executable with this hash ran", the verifier has to trust the translator, or
  run it again and compare keys, which makes the translator deterministic, public and trusted. A
  guest that checks the translation against the x86 bytes before running it would keep one trust
  base, but such a checker is as large as the emulator's decoder plus the translator's rules, and
  the key is still one per program.
- **Effort.** 3 to 5 person-months for the integer subset the three Fibonacci executables use,
  more with vectors and floats.

**Compared with more work on the emulator.** The emulator already decodes each instruction once
into a form and calls one function per form, with `cmp` or `test` joined to the jump that follows.
Its remaining cost is the call per form, bounds checks on memory, and 64-bit arithmetic on a
32-bit machine. A fixed set of further joined forms keeps the single verifying key. Forms chosen
per program would need a guest per program, and then translation is the better use of that
change.

## 4. rustc on the Rust dialect

`tests/dialect/README.md`: in a module with `#![dialect(Rust)]` overflow, division by zero and a
bad index panic, and "It is sugar for ordinary Rattle. The borrow checker, MIR, the logic and the
backends never see it". A file named `.rs` is in the dialect with no attribute.

**Trial** (*measured*). `rattle/fib/src/main.rt` of this repository (99 lines) compiles with rustc
1.91 after three changes: the `#![dialect(Rust)]` line is removed, `use std::io;` is replaced by a
six-line module with Rattle's `io::read(file, buffer)` and `io::write(file, bytes)`, and
`fn main() -> u8` is wrapped, since Rust's `main` cannot return `u8`. The result prints the same
values as the Rattle executable (55 for n = 10, 2754320626097736315 for n = 100,000).

**What breaks in general.**

- Contracts, ghost code and `#[total]`-style marks are not Rust. The dialect's README says a
  `.rs` file cannot hold them, so a program with contracts is a `.rt` file that rustc cannot
  parse.
- Rattle's `std` is its own library (76,749 lines) with other signatures. Each program needs a
  shim, or a port of the library.
- The dialect differs from Rust in listed ways (a panic always aborts, older editions change only
  when temporaries are dropped).

**What it attests.** A run of what rustc and LLVM made from the source text. Nothing ties it to
the MIR that Rattle proved or to the executable that Rattle built. The cost is that of a Rust
guest, 10.0 cycles per iteration plus 4,071 (*measured* for the Rust Fibonacci guest here). This
route is the speed reference, not a way to prove a Rattle program.

## 5. The proof checker or the compiler in the guest

The combined statement would be: "AnTT accepted the theorem for MIR `M`, the compiler built
executable `E` from `M`, and `E` ran on this input with this output". It would spare the verifier
from running the checker.

*Measured* on the binaries built for this repository:

| binary | size | instructions (objdump) | that name a 256-bit register |
|---|---|---|---|
| `antt` (static, musl) | 60.9 MB | 10.4 million | 61 |
| `rattle` (static, musl, with AnTT) | 111.9 MB | 19.0 million | 262,435 |

- The checker uses almost no AVX2, but 609,629 of its instructions use SSE registers, well beyond
  the scalar SSE2 subset of the emulator. The compiler needs AVX2 throughout.
- `antt check --no-cache -j 1` on one 61-line module of AnTT's own library
  (`antt/lib/src/Bool/Negation.antt`) takes 0.23 s and 53 MB; a smaller one (`Sum.antt`) 0.09 s
  and 45 MB. `perf` was not available, so the instruction count is an estimate: about 10^9. At
  90 cycles per instruction that is about 10^11 Ziren cycles, or roughly an hour on one GPU at the
  rate measured here (3.77 s per 100 million cycles), for a module of 61 lines.
- A program's theorem rests on the contracts of `core` and `std` (346,836 lines of AnTT) and on
  the backend's proofs (1.86 million lines). Checking those is hours of processor time on many
  cores, 10^13 instructions or more, and so 10^15 Ziren cycles through the emulator.

The checker is deterministic and public, so a verifier who doubts a proof can run it. Putting it
in the guest buys little and is out of reach by four or more orders of magnitude.

## How the measurements were made

- Line counts: `find DIR -name '*.rt' | xargs cat | wc -l`, and the same for `*.antt`.
- MIR files: the `mir` step for each crate of the Fibonacci program, with the options that
  `bootstrap/steps.sh` gives the `object` step.
- rustc trial: rustc 1.91.0, `--edition 2021 -O`.
- Binary sizes and instruction counts: `ls -l`, and `objdump -d` with a count of the lines that
  name `ymm`.
- Checker runs: `/usr/bin/time` around `antt check --no-cache -j 1 FILE`.
- Fibonacci cycles: the tables in the [README](../README.md); the 35.3 cycles per x86 instruction
  and the Rust guest's 10.0 cycles per iteration are from the emulator commits and `rust-fib/` in
  this repository.
