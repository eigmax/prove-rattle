# A checked contract, and a proof of the run of the checked executable

The Fibonacci and transformer executables of this repository are built with `--unproved`: the
compiler checks no proof for them. This page builds one small program by the other route, in
which the Rattle compiler checks every proof before it writes the executable, and then proves a
run of exactly that executable with Ziren.

Every command below was run; the output shown is the real output, trimmed.

## 1. The program

[rattle/contract-dot](../rattle/contract-dot) reads two vectors of bytes from standard input (the
first half of the input and the second half, at most 4,096 bytes each) and prints their dot
product in decimal.

The function that matters is in plain Rattle, where `+`, `*` and an index are not checked when
the program runs, so the compiler demands a proof that none of them can fail
([src/kernel.rt](../rattle/contract-dot/src/kernel.rt)):

```rattle
#[total]
pub fn dot(a: &[u8], b: &[u8]) -> u64
    requires { (length a.now ≡ length b.now) × (length a.now ≤ 65536) }
    ensures { result ≡ specs.dot a.now b.now }
{
    let mut sum: u64 = 0;
    let mut index: usize = 0;
    while index < a.len() {
        sum += (a[index] as u64) * (b[index] as u64);
        index += 1;
    }
    sum
}
```

- **Precondition** (`requires`): the two slices are equally long and hold at most 65,536 bytes.
- **Postcondition** (`ensures`): the result is `specs.dot`, a function of the logic that is
  defined by recursion on the number of pairs
  ([specs/Lib.antt](../rattle/contract-dot/specs/Lib.antt)):
  `dot_of_first 0 = 0`, `dot_of_first (n + 1) = dot_of_first n + a[n] * b[n]`, and
  `dot a b = dot_of_first (length a) a b`. These are natural numbers without a bound, so the
  postcondition also says that the 64-bit sum did not wrap.
- `#[total]`: the function returns for every input that meets the precondition. It may not
  panic, and its loop needs a measure that decreases.

The proof is a loop invariant with a measure
([proofs/Invariants.antt](../rattle/contract-dot/proofs/Invariants.antt)): after `index` turns
`sum` is `dot_of_first index a b`, `index` is at most the length, and `sum` is at most
`index * 65025`; the measure is `length a - index`. From the invariant the compiler writes the
goals (the invariant holds at entry, each turn keeps it, the index is in bounds for both slices,
the multiplication and the additions do not overflow, the measure decreases, the invariant at
exit gives the postcondition), and the tactic named in
[proofs/Lib.antt](../rattle/contract-dot/proofs/Lib.antt) proves each one. That tactic is the
standard library's `with_elements`, which knows the lemma that connects reading an element in
bounds with the `get_or` of the specification.

`main` ([src/main.rt](../rattle/contract-dot/src/main.rt)) is in Rattle's Rust dialect, where
arithmetic and indices are checked when the program runs. It reads at most 8,192 bytes, rejects
an odd count, splits the input in two halves, calls `dot` and prints the result. It has no
contract of its own. The compiler still has to prove, at the call, that the two halves meet the
precondition of `dot`.

## 2. The build that checks

Rattle's checked route is its Bazel build. The compiler's own steps do the checking; Bazel only
orders them: `logic` and `contracts`, `theorem` and `typing` for the program logic and for each
library crate (core, os, access, global, alloc, heap, std), then for the program `theorem`,
which checks every proof of the crate with the AnTT proof checker, and `verdict`, which checks
the whole program and writes the executable. No executable is written unless every step passes.

[rattle/build-contract.sh](../rattle/build-contract.sh) copies the crate into a Rattle checkout
and builds two targets ([BUILD.bazel](../rattle/contract-dot/BUILD.bazel)): `dot_product`, a dev
build, and `dot_product.o3`, with every optimisation pass.

```console
$ rattle/build-contract.sh $RATTLE_CHECKOUT $RATTLE $BAZEL out/contract --output_user_root=$BAZEL_ROOT
INFO: Analyzed 2 targets (174 packages loaded, 8149 targets configured).
INFO: Found 2 targets...
INFO: Elapsed time: 113.993s, Critical Path: 113.16s
INFO: 68 processes: 9 internal, 59 linux-sandbox.
INFO: Build completed successfully, 68 total actions
03e2d1f99ea4613476c0f1e1b82efbd412a640182a2e2146cdb9fcae67fc6ef7  out/contract/dot
23d5532a90b87c67ca86e3fd22cfdf88e2e967469de29a94c0bac4b96dd3dadd  out/contract/dot-o3
```

`$RATTLE` is the same compiler as in [the walkthrough](WALKTHROUGH.md), and `$BAZEL` is Bazel
9.3.1, the version that the checkout names (one 62 MB executable from the Bazel release page).
This output is of a build after `bazel clean`: all 59 checking and compiling steps ran again,
those of the program logic and the standard library included, in 114 s on 16 threads. Bazel's
output takes about 9 GB of disk. This build and the earlier one that wrote the checked-in files
gave the same bytes. The two executables are checked in:

| file | build | bytes | SHA-256 |
|---|---|---|---|
| [rattle/contract-dot/dot](../rattle/contract-dot/dot) | dev | 88,240 | `03e2d1f99ea4613476c0f1e1b82efbd412a640182a2e2146cdb9fcae67fc6ef7` |
| [rattle/contract-dot/dot-o3](../rattle/contract-dot/dot-o3) | O3 | 72,160 | `23d5532a90b87c67ca86e3fd22cfdf88e2e967469de29a94c0bac4b96dd3dadd` |

## 3. What "checked" covers

For each of the two executables, Rattle checked the following. The statements are those of
Rattle's own documentation (`docs/THREAT_MODEL.md`, `docs/THREAT_MODEL_DETAILS.md` and
`compiler/backend/refinement/README.md` in its repository), applied to this program.

1. **The contract of `dot`, about the compiler's intermediate form (MIR).** For every pair of
   slices that meets the precondition, the MIR of `dot` reads no element out of bounds, overflows
   no addition or multiplication, ends, and returns `specs.dot a b`. The AnTT proof checker
   accepted a proof of each goal. Rattle's proofs are about MIR, not about the source text.
2. **The call in `main`.** The MIR of `main` calls `dot` only with slices that meet its
   precondition, and the whole program's MIR has no undefined behaviour for any input.
3. **From MIR to the bytes of the executable.** A build that checks proofs writes its executable
   with the verified backend, whose theorem says that every run of the executable corresponds to
   a run of its MIR: the same system calls in the same order, the same end. Rattle's
   documentation states that "a proved program has its theorem in a dev build and at O3", so
   this holds for both files above, and the program has no foreign code, which is the case the
   theorem covers. So the guarantee of the first two points carries over to the x86-64 code: in
   every run of `dot` or `dot-o3`, the loop of `dot` indexes in bounds, does not overflow, ends
   and leaves the dot product, as defined in `specs/Lib.antt`, in its result.

What it does **not** cover:

- **The text that the program prints.** `main` has no contract, so no theorem says that the
  decimal digits on standard output are the value that `dot` returned, or which bytes of the
  input reach `dot`. That part is ordinary code in the Rust dialect, proved only free of
  undefined behaviour (it may panic). Section 4 tests it; a contract for `main` about its input
  and output would close this gap and is not written here.
- **Running out of a resource.** The backend's theorem allows the executable to abort for lack
  of stack at any call, or when Linux refuses memory.
- **What Rattle itself trusts**: the AnTT checker (kernel, elaborator, cache); the front end
  that lowers source to MIR and reads the contract; the definitions (the semantics of MIR, the
  program logic, the statements of the theorems, the standard library's contracts); the model of
  x86-64 and Linux; the driver that calls the checker and writes the file; the `rattle`
  executable itself, whose backend source is verified but whose binary comes from a bootstrap
  that is not; Bazel and the build rules. The build printed no axiom, and wrote no
  `.verdict.axioms` file: the proofs use none.
- **The specification.** `specs.dot` is what a reader has to review. It reads an index past the
  end of a list as 0; under the precondition no such index is read.

Rattle's backend theorem is about a process on Rattle's model of an x86-64 processor and Linux.
The proof below is about a run on this repository's emulator, which is tested against a real
processor but not proved to match that model. The Ziren proof therefore says: *the emulator,
given the executable with this SHA-256 and this input, produced this output and exit status*.
Rattle's check says: *the executable with this SHA-256, run on the modelled processor, computes
the dot product in `dot` without fault*. The two statements meet in the SHA-256 of the file; what
joins them is the emulator's agreement with the processor, which is tested, not proved.

## 4. A version that violates its contract

[rejected/kernel.rt](../rattle/contract-dot/rejected/kernel.rt) is the same function without the
first half of the precondition:

```rattle
#[total]
pub fn dot(a: &[u8], b: &[u8]) -> u64
    requires { length a.now ≤ 65536 }
    ensures { result ≡ specs.dot a.now b.now }
```

Now `b` may be shorter than `a`, so `b[index]` can be out of bounds, and a function marked
`#[total]` may not panic. With that file in place of `src/kernel.rt` the build stops in the
`theorem` step and writes no executable. The checker names the goal that it cannot prove
([rejected/message.txt](../rattle/contract-dot/rejected/message.txt) has all of it):

```text
error: `kernel-dot` has goals that its tactic doesn't prove
  --> tests/programs/dot_rejected/src/kernel.rt:10:1
   |
10 | pub fn dot(a: &[u8], b: &[u8]) -> u64
   | ^
    ...
      element-a : { value : ℕ; is : get_elem? args.a.now loop-index.index ≡ Some element-a.value; }
      ranges-a : { value : element-a.value < (2 ^ 8); }
    goal check_bound-2-allowed, line 17 : (⟦len ≤ index⟧ where index = loop-index.index, len = length args.b.now) → (kernel-dot-panics_only_if this-call args.a args.b)
    if a goal is false, fix the code, its contract or an invariant
```

The goal says: if the index is at or past the length of `b` (line 17 is the line of
`b[index]`), then the function's contract must allow a panic. It does not, and nothing known
at that point bounds the length of `b`, so the goal is false and no proof exists. The message is
the same kind that an unfinished proof gets; what makes this one a violation is that the goal is
false: for `a = [1]` and `b = []` the function reads `b[0]`.

The first version of this crate was rejected too, for a different reason: with the default
tactic `auto` the true goal `loop-index-preserved` stayed unproved, because `auto` does not know
the lemma about `get_or`. Naming the tactic `with_elements` was the whole fix. That was an
unfinished proof, not a violation, and it is not kept as the negative example.

## 5. Run it on the emulator

[emulator/tests/contract.rs](../emulator/tests/contract.rs) runs both executables on the
emulator on inputs of 0, 2, 6, 1,000 and 8,192 bytes, against a dot product computed in the test
and against the same executable on the processor, and checks that an odd or too long input exits
with status 2. The O3 build's loop is vectorised (`vpmovzxbw`, `vpmaddwd`, `vpaddq`); the
emulator got those instructions for it, each tested against the processor
([emulator/tests/avx.rs](../emulator/tests/avx.rs)).

```console
$ cargo test --release -p x86emu --test contract
test an_odd_or_long_input_exits_with_two ... ok
test emulated_output_is_the_dot_product ... ok
test emulated_run_agrees_with_the_processor ... ok
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
```

## 6. Execute, prove and verify

[scripts/dot-input.py](../scripts/dot-input.py) writes a pseudo-random input and the output that
the program has to print.

```console
$ python3 scripts/dot-input.py 8192 1 dot-8192.bin dot-8192.out
$ cat dot-8192.out
67187565
$ cargo run --release -p prove-rattle -- --elf rattle/contract-dot/dot-o3 --input dot-8192.bin --expect dot-8192.out
x86-64 executable   sha256 23d5532a90b87c67ca86e3fd22cfdf88e2e967469de29a94c0bac4b96dd3dadd
standard input      sha256 a89c4b45ae8a2dac63911f153cff29d4d59f8d61c5579f93a53e8d078ce5415d  (8192 bytes)
exit status         0
standard output     "67187565\n"
x86 instructions    3060
zkVM cycles         1910188  (624.2 per x86 instruction)
executor time       0.22 s
checked             the output equals dot-8192.out
```

The dev build runs 70,864 x86 instructions (5,335,594 Ziren cycles) on this input, the O3 build
3,060 (1,910,188): its loop is vectorised, with 16 pairs of bytes in each vector instruction.

One RTX 5090, compressed proof (the GPU prover and the Ziren revision are those of
[the transformer page](TRANSFORMER.md#9-prove-and-verify)):

```console
$ ZKM_PROVER=cuda cargo run --release -p prove-rattle -- --elf rattle/contract-dot/dot-o3 --input dot-8192.bin --expect dot-8192.out --prove compressed
x86-64 executable   sha256 23d5532a90b87c67ca86e3fd22cfdf88e2e967469de29a94c0bac4b96dd3dadd
standard input      sha256 a89c4b45ae8a2dac63911f153cff29d4d59f8d61c5579f93a53e8d078ce5415d  (8192 bytes)
exit status         0
standard output     "67187565\n"
x86 instructions    3060
zkVM cycles         1910188  (624.2 per x86 instruction)
executor time       0.23 s
checked             the output equals dot-8192.out
guest verifying key 0x003fabe47ebc53617b4128fcdbd9f1f3f55f0193a8b9e1c5f698a2f6178df6ea
proof kind          compressed
proving time        2.7 s
verified            yes, in 0.04 s, with the public values above
saved               proof.bin  (270596 bytes)
```

CPU (16 threads, one shard at a time, under a 64 GB memory cap), Ziren `2cfde11b5`:

```console
$ SHARD_BATCH_SIZE=1 TRACE_GEN_WORKERS=1 RECORDS_AND_TRACES_CHANNEL_CAPACITY=1 ZKM_PROVER=cpu cargo run --release -p prove-rattle -- --elf rattle/contract-dot/dot-o3 --input dot-8192.bin --expect dot-8192.out --prove compressed
guest verifying key 0x007ffede800f3ae3716f6a720b009b3034a0a3e68bd446f7f5adadb4e352b713
proof kind          compressed
proving time        472.7 s
verified            yes, in 0.03 s, with the public values above
saved               proof.bin  (270596 bytes)
```

| executable | x86 instructions | Ziren cycles | one GPU, compressed | CPU, compressed | proof | verification |
|---|---|---|---|---|---|---|
| `dot` (dev) | 70,864 | 5,335,594 | 4.8 s | not run | 270,596 bytes | 0.04 s |
| `dot-o3` | 3,060 | 1,910,188 | 3.8 s, and 2.7 s in a second run (shown above) | 472.7 s | 270,596 bytes | 0.04 s |

The GPU proofs were made while the server's CPUs were shared with the CPU proof above. Each
proof was verified against the public values of the
executor run: the SHA-256 of the checked executable, the SHA-256 of the input, status 0, the
instruction count and the output `"67187565\n"`. The numbers are in
[data/contract.csv](../data/contract.csv) and [data/contract-proofs.csv](../data/contract-proofs.csv),
the logs in [logs/contract-prove.txt](../logs/contract-prove.txt).

So for `rattle/contract-dot/dot-o3`, SHA-256 `23d5532a…dadd`: Rattle checked the contract of `dot`
for this executable (section 3), and Ziren proved that the emulator ran this executable on the
input with SHA-256 `a89c4b45…415d` to the output `67187565`.
