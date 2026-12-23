# Transformer inference in Rattle, proved with Ziren

A decoder-only transformer written in Rattle generates text token by token; the run of its x86-64
executable on the emulator is proved with Ziren. The proof's public values name the executable,
the model and prompt (as one hash of standard input) and the generated tokens.

Every command below was run on an x86-64 server; the output shown is the real output, trimmed.
The Rattle compiler, the Ziren revision and the toolchains are those of
[the walkthrough](WALKTHROUGH.md); `$RATTLE_CHECKOUT` and `$RATTLE` are the Rattle clone and the
compiler built there. The measurements are in [data/](../data): `transformer.csv`,
`transformer-agreement.csv`, `transformer-stdin.csv` and `transformer-proofs.csv`.

## 1. The model

The weights are the `stories260K` checkpoint of the [llama2.c](https://github.com/karpathy/llama2.c)
project, with its 512-token vocabulary: a Llama 2 architecture trained on the TinyStories data
set.

| | |
|---|---|
| embedding size | 64 |
| layers | 5 |
| attention heads | 8, with 4 key and value heads (two query heads share one) |
| feed-forward size | 172 |
| vocabulary | 512 tokens |
| positions | 512 |
| parameters | 260,032 (the embedding is also the classifier) |

| file | bytes | SHA-256 | source |
|---|---|---|---|
| `stories260K.bin` | 1,056,540 | `b0a507e7ad0f626624f17112325e66691f9076d622e1d3274d103d00299f2696` | `https://huggingface.co/karpathy/tinyllamas/resolve/main/stories260K/stories260K.bin` |
| `tok512.bin` | 6,227 | `037cb335abb25d1fa9e8ecae30ed2a3a8ace9302862ebcdc05d51a6bbb10c312` | `https://huggingface.co/karpathy/tinyllamas/resolve/main/stories260K/tok512.bin` |

The model card of `karpathy/tinyllamas` declares the MIT licence, and llama2.c is MIT too. The
two files derived from them are checked in with that notice ([NOTICE](../NOTICE)):
[ml/stories260K.rtlm](../ml/stories260K.rtlm), the integer model that the program reads, and
[ml/tok512.bin](../ml/tok512.bin), the unchanged vocabulary, which only the scripts use to turn
text into tokens and back. [ml/fetch.sh](../ml/fetch.sh) downloads the originals and checks
their hashes.

One forward step is the one of llama2.c's `run.c`: token embedding; in each layer RMS
normalisation, attention with rotary position encoding and a key and value cache, a residual
addition, RMS normalisation, a feed-forward block `w2(silu(w1 x) * w3 x)`, a residual addition;
then RMS normalisation and the classifier. Decoding is greedy: the next token is the first index
of the largest logit.

## 2. Integer arithmetic

The proved program has no floating point. [ml/llm.py](../ml/llm.py) holds two models:
`FloatModel`, the float32 forward step of `run.c`, and `IntModel`, the integer one, which is the
specification of the Rattle program.

- **Activations** are fixed-point numbers with 16 fraction bits (Q16) in 32 bits. Sums are 64
  bits.
- **Weights.** Each row of a weight matrix is stored as signed bytes `w8` with one 32-bit
  multiplier `m`, so that the row is approximately `w8 * m / 2^24`; `m` is the row's largest
  magnitude divided by 127. A matrix times a vector is, for each row,
  `(sum of w8[c] * x[c]) * m >> 24`. The embedding row of a token is `w8 * m >> 8`.
- **RMS normalisation.** `r = isqrt(sum of x^2 / dim + eps)` with `eps = 10^-5` in Q32 and an
  integer square root by a bit loop; `inverse = 2^32 / r` (one unsigned division); then
  `y = ((x * gain >> 16) * inverse) >> 16`.
- **Rotary encoding.** cos and sin of every position and pair come from a table in the model
  file, in Q16.
- **Attention.** A score is `((q . k) >> 16) * (2^16 / sqrt(head size)) >> 16`. Softmax uses
  `e^-d = 2^-(d / ln 2)` on the distance `d` to the largest score: the whole part of the exponent
  is a shift and the fraction indexes a table of 256 values of `2^(-i/256)`. The weighted sum of
  values is divided by the sum of the weights, rounding down (one signed division per output).
- **SiLU.** `x * sigmoid(x) >> 16`, with the logistic function from a table of 513 values on
  [-8, 8] (step 1/32) and linear interpolation; outside that range it is 0 or 1.
- **Rounding.** Every shift right is arithmetic, so it rounds toward minus infinity, in Python,
  in Rattle's Rust dialect and in Rust alike.

The two tables are constants of the source ([tables.rs](../rattle/transformer/src/tables.rs),
written by `ml/tool.py tables`); the cos and sin table, the multipliers and the normalisation
gains are part of the model file, so of standard input.

### Agreement with float32

```console
$ ml/fetch.sh ml/weights
$ python3 ml/tool.py convert ml/weights/stories260K.bin ml/stories260K.rtlm
dim 64 hidden 172 layers 5 heads 8 kv heads 4 vocabulary 512 positions 512: 292640 bytes
$ python3 ml/tool.py agree ml/weights/stories260K.bin ml/stories260K.rtlm ml/tok512.bin 64
prompt,tokens,same_free_running,first_difference,same_next_token,largest_logit_difference
"",64,61,61,63,0.3047
"Once upon a time",64,58,57,63,0.3047
"Lily and Tom",64,64,-1,64,0.2825
"One day, a little dog",64,55,55,63,0.3249
"The sun was",64,64,-1,64,0.2977
"There was a big red ball",64,13,13,63,0.3002
"Mom said",64,36,35,62,0.2919
"A cat named",64,64,-1,64,0.5922
```

For 8 prompts and 64 generated tokens each:

- **Next token, same context:** when both models are fed the float model's text, the integer
  model picks the same next token in 506 of 512 positions (98.8%). The largest difference of a
  logit is 0.28 to 0.59.
- **Free running:** each model continues its own text. For 3 of the 8 prompts all 64 tokens are
  the same; for the others the first different token is at position 13, 35, 55, 57 and 61, and
  after it the two texts go different ways, as any two greedy decoders do after one different
  choice.

The difference comes from the 8-bit weights, not from the fixed-point arithmetic. In a side
experiment (not among the scripts here) a float32 model with the same 8-bit rows agreed with the
original in 506 of 512 positions too, and one with 16-bit rows in 512 of 512 (largest logit
difference 0.002). The model file keeps 8 bits, which halves the input to hash and read against
16 bits; a 16-bit file would track float32 closer.

The integer model's text for "Once upon a time", 32 tokens, the run that is proved below:

> Once upon a time, there was a little girl named Lily. She loved to play outside in the park.
> One day, she saw

## 3. The program in Rattle

[rattle/transformer/src](../rattle/transformer/src) is three files in Rattle's Rust dialect
(files named `.rs`): `main.rs` reads all of standard input into a vector, calls `model::run` and
writes the tokens; `model.rs` is the integer forward step of section 2, with the key and value
cache; `tables.rs` holds the two tables. The dialect checks every addition, multiplication and
index when the program runs, and a failed check ends the program.

Standard input is the model file followed by the prompt:

| part | content |
|---|---|
| header, 16 words of 32 bits | magic `RTLM`, embedding size, feed-forward size, layers, heads, key and value heads, vocabulary, positions, attention scale, number of 32-bit table words, number of weight bytes |
| 32-bit tables | row multipliers and normalisation gains of every layer, then cos and sin for every position |
| weight bytes | the embedding, then for every layer the seven matrices |
| prompt | number of prompt tokens, number of tokens to generate, then the prompt tokens as 16-bit words |

Standard output is the generated tokens as 16-bit little-endian words. The exit status is 0, 1
if a read or a write fails, or 2 if the input is not a model and a prompt that fit together.
For each prompt token but the last the program runs the forward step without the classifier;
then it generates.

The same `model.rs` and `tables.rs` also compile with rustc: the Rust guest of section 8
includes these two files by path, so the two programs run the same source.

### Build

```console
$ rattle/build-transformer.sh $RATTLE_CHECKOUT $RATTLE out/o3 o3
note: this build checks no proof, so no theorem covers it
9afac4579c1956748f25c856f72a88b1391804f0c03da56717309b7c7d9d0bd7  out/o3/transformer
$ rattle/build-transformer.sh $RATTLE_CHECKOUT $RATTLE out/dev dev
note: this build checks no proof, so no theorem covers it
304862d7c5f94071a72d71aa08c06d5b9c7efd77c2248580ccf4f04c2edcae8f  out/dev/transformer
```

The script runs `rattle build --unproved -O3` (or without `-O3`) on the program and the
standard library's sources. It first copies the program to `tests/programs/transformer` of the
checkout, because the compiler puts the source file names into the executable. A build takes
about one second, and a second build gives the same bytes. Both executables are checked in:
[transformer-o3](../rattle/transformer/transformer-o3) (147,088 bytes) and
[transformer-dev](../rattle/transformer/transformer-dev) (145,992 bytes). As the note says, no
proof was checked for them; [the contract page](CONTRACT.md) shows the route that checks.

**Vector code.** The compiler offers no option that keeps AVX2 out of the code (only
`--processor`, which selects a newer processor), so nothing was chosen there, and the emulator
got the instructions instead (section 5). In this program the O3 generator vectorises the
embedding loop and the copies of the standard library. It does not vectorise the inner
products, because each addition is checked for overflow. One multiply-add of the O3 build is
these eight instructions:

```text
movsx  r9, BYTE PTR [r10+r8*1]     ; weight
movsxd rax, DWORD PTR [r12+r8*4]   ; activation
imul   r9, rax
add    r11, r9
jo     overflow
inc    r8
cmp    r8, rsi
jb     back
```

### Native run against the references

```console
$ python3 ml/tool.py input ml/stories260K.rtlm ml/tok512.bin "Once upon a time" 8 in-8.bin
prompt tokens [1, 403, 407, 261, 378]
$ python3 ml/tool.py run in-8.bin ml/tok512.bin > py-8.out
Once upon a time, there was a little girl
$ od -An -tu2 py-8.out
   432   383   286   261   376   298   315   421
$ rattle/transformer/transformer-o3 < in-8.bin | cmp - py-8.out && echo same
same
```

The output of the O3 and dev executables on the processor is byte for byte the output of the
integer reference, for 1, 8, 32 and 64 tokens of this prompt and for the 8 prompts of
[ml/vectors.txt](../ml/vectors.txt) (12 tokens each).

## 4. Tests

```console
$ cargo test --release -p x86emu
test result: ok. 2 passed; 0 failed; ...      (avx)
test result: ok. 3 passed; 0 failed; ...      (contract)
test result: ok. 6 passed; 0 failed; ...      (fib)
test result: ok. 2 passed; 0 failed; ...      (flags)
test result: ok. 2 passed; 0 failed; ...      (image)
test a_bad_input_exits_with_two ... ok
test emulated_tokens_are_the_reference_tokens ... ok
test an_observed_run_is_the_same_run ... ok
test the_dev_build_gives_the_same_tokens ... ok
test emulated_run_agrees_with_the_processor ... ok
test a_limit_stops_both_runs_at_the_same_instruction ... ok
test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.87s
```

- [emulator/tests/transformer.rs](../emulator/tests/transformer.rs): the O3 executable on the
  emulator gives the reference tokens for the 8 vectors; the dev executable for one; three
  vectors are also run on the processor and compared; a cut or changed input exits with 2; a run
  that takes every instruction on its own executes the same number of instructions as the fast
  one; and a limit that ends the run inside a loop ends both at the same instruction, for 48
  limits.
- [emulator/tests/avx.rs](../emulator/tests/avx.rs): each new instruction against the processor
  (section 5).

## 5. What the emulator needed

**Instructions.** The executables use instructions that the Fibonacci programs did not. Each was
added to the emulator, and [emulator/tests/avx.rs](../emulator/tests/avx.rs) runs every one on
16 pairs of 32-byte operands on the emulator and on the processor and compares the whole
destination register:

| group | instructions |
|---|---|
| 64-bit integer vectors | `vpmuludq`, `vpaddq`, `vpsrlq` and `vpsllq` by a constant, `vpunpcklqdq`, `vpunpckldq`, `vpermq` |
| widening loads | `vpmovsxbd`, `vpmovsxdq`, `vpmovzxbw` |
| halves of a 256-bit register | `vextracti128`, `vinserti128` |
| between a vector and a general register | `vmovd`, `vmovq` |
| for the checked dot product of [the contract page](CONTRACT.md) | `vpmaddwd`, `vpand`, `vandps` |
| BMI, on general registers | `shlx`, `shrx`, `sarx`, `andn`, `blsr` |

**Cost.** With only those additions the O3 run of 1 token took 1,419 M Ziren cycles for 12.7 M
x86 instructions: 112 cycles per x86 instruction, three times the 35.3 of the Fibonacci loop. A
count of the executed instructions by address showed why: 92% of them are in seven loops of 8 to
11 instructions, one multiply-add per turn, and of those instructions `inc` went through the
general decoder and the loads, `imul` and `jo` through the slowest decoded path. Two changes,
each its own commit:

| emulator | cycles, 1 token | cycles per x86 instruction | cycles of each further token |
|---|---|---|---|
| with the new instructions only | 1,419,239,579 | 112.0 | 309.8 M |
| a decoded form for `inc` and `dec` | 1,152,229,696 | 91.0 | 250.0 M |
| one form for the loop of an inner product | 152,635,042 | 12.1 | 29.5 M |

The loop form recognises the instruction sequence above when the loop is first decoded (also
with a second `cmp`/`jcc` pair, with the limit in memory, and with a pointer reloaded from the
stack in each turn). One dispatch then runs whole iterations: it reads what stays the same once,
runs the turns that are certain to continue as two loads, one multiplication and one checked
addition, and gives the last turn, an overflow, a read that fails and the end of the instruction
allowance to an exact path. The count of x86 instructions that the guest commits is unchanged
(12,666,573), and the tests compare it with a run that takes every instruction on its own.

After it, one multiply-add costs about 31 cycles inside the loop form (7.1 M cycles for 226,560
multiply-adds per token, from a profile of the guest by function). The rest of a token's 29.5 M
cycles is the code around the loops: about 243 thousand x86 instructions per token at about 90
cycles each, which is normalisation, attention scores, softmax, SiLU and the loop set-up, in
instruction forms that the Fibonacci loop never used (loads with sign extension, `imul`, shifts,
`jo`, comparisons with memory).

**What the profile still points at** (not done):

- The two attention loops over the cached positions (the score `q . k`, whose loop starts with a
  bounds check, and the weighted sum of values, which stores each element) are not in the form.
  They are why a token costs more as the text grows: 29.5 M cycles for the second token, 73.7 M
  for tokens 33 to 64.
- Copies of 32 bytes (`vmovups`) go through the general decoder at about 300 cycles each, which
  is the whole cost of reading standard input (section 7).

## 6. Execute in the Ziren executor

The guest is the one of the walkthrough: it hashes the executable and standard input, runs the
emulator, and commits both hashes, the exit status, the count of x86 instructions and standard
output.

```console
$ cargo run --release -p prove-rattle -- --elf rattle/transformer/transformer-o3 --input in-8.bin --expect py-8.out
x86-64 executable   sha256 9afac4579c1956748f25c856f72a88b1391804f0c03da56717309b7c7d9d0bd7
standard input      sha256 3815dccdd77db5116d581f83688f35d99570c87ea467e6b2c44814f61d9a7f70  (292658 bytes)
exit status         0
standard output     16-bit words [432, 383, 286, 261, 376, 298, 315, 421]
x86 instructions    32679175
zkVM cycles         379038574  (11.6 per x86 instruction)
executor time       1.24 s
checked             the output equals py-8.out
```

The hash of standard input covers the model and the prompt together; the hash of the model file
alone is `b2e02df5…c987` and a verifier who wants to name the model recomputes the input from
it and the prompt.

| generated tokens | steps | x86 instructions | Ziren cycles | cycles per x86 instruction | cycles of each further token |
|---|---|---|---|---|---|
| 1 | 5 | 12,666,573 | 152,635,042 | 12.1 |  |
| 2 | 6 | 15,491,042 | 182,142,272 | 11.8 | 29.5 M |
| 4 | 8 | 21,173,894 | 243,887,188 | 11.5 | 30.9 M |
| 8 | 12 | 32,679,175 | 379,038,574 | 11.6 | 33.8 M |
| 16 | 20 | 56,237,886 | 694,630,463 | 12.4 | 39.4 M |
| 32 | 36 | 105,549,542 | 1,508,655,286 | 14.3 | 50.9 M |
| 64 | 68 | 212,952,467 | 3,866,896,636 | 18.2 | 73.7 M |

A step is one forward pass; the 5-token prompt takes 4 steps without the classifier before the
first generated token. Per token the O3 build executes 2.82 M x86 instructions at first
(12.5 per multiply-add over the whole step; 10.0 inside the loops) and 3.36 M for tokens 33 to
64.

![Cycles of each further token](figures/transformer-cycles-per-token.svg)

The dev build runs the same tokens in 24.6 M x86 instructions and 2,055 M cycles for 1 token
(83.6 cycles per x86 instruction): its inner loop is a different sequence, which the loop form
does not recognise.

## 7. Standard input and memory

The cost of input was measured with files of zero bytes, which the program reads completely and
then refuses (exit status 2):

| input | Rattle O3 on the emulator: x86 instructions | Ziren cycles | Rust guest: Ziren cycles |
|---|---|---|---|
| 1 MiB | 265,770 | 79,623,555 | 3,562,341 |
| 2 MiB | 502,034 | 150,888,390 | 7,117,669 |
| 4 MiB | 973,391 | 293,342,192 | 14,228,325 |
| 8 MiB | 1,914,321 | 578,106,079 | 28,449,637 |
| 16 MiB | 3,795,387 | 1,147,556,093 | 56,892,261 |
| 32 MiB | 7,556,928 | 2,286,430,086 | 113,777,509 |
| 64 MiB | the guest ends with exit code 1 | | 227,548,005 |
| 128 MiB | the guest ends with exit code 1 | | 455,088,997 |

- **Rattle on the emulator: 71 M cycles per MiB** (0.24 M x86 instructions per MiB at about 300
  cycles each). The program grows a vector by doubling, so each byte is zeroed and copied about
  twice with 32-byte `vmovups` instructions, which the emulator runs through its general decoder.
  For this model (0.28 MiB) that is about 20 M cycles, 13% of the 1-token run.
- **Rust guest: 3.56 M cycles per MiB**, which is the SHA-256 of the input and one copy.
- **Memory.** The emulator gives the x86 program one address space of 512 MiB for the image, the
  heap and a 1 MiB stack, and never reuses an unmapped address. The transformer maps 4.7 MB for
  this model. An input of 32 MiB ran; 64 MiB did not (the guest ends with exit code 1, since the
  doubling vector and its abandoned copies no longer fit). The Rust guest ran 128 MiB.

## 8. The same transformer in Rust for the zkVM

[rust-transformer](../rust-transformer) is a Ziren guest in Rust that includes
`rattle/transformer/src/model.rs` and `tables.rs` and runs them on the same input, without an
emulator. It commits the SHA-256 of the input, the status and the tokens.

```console
$ cargo run --release -p prove-rattle --bin rust-transformer -- --input in-8.bin --expect py-8.out
input               sha256 3815dccdd77db5116d581f83688f35d99570c87ea467e6b2c44814f61d9a7f70  (292658 bytes)
status              0
output tokens       [432, 383, 286, 261, 376, 298, 315, 421]
checked             the output equals py-8.out
zkVM cycles         36722260
executor time       0.35 s
```

| generated tokens | Rust guest, cycles | Rattle O3 on the emulator, cycles | ratio |
|---|---|---|---|
| 1 | 14,942,013 | 152,635,042 | 10.2 |
| 2 | 17,994,977 | 182,142,272 | 10.1 |
| 4 | 24,160,327 | 243,887,188 | 10.1 |
| 8 | 36,722,260 | 379,038,574 | 10.3 |
| 16 | 62,776,741 | 694,630,463 | 11.1 |
| 32 | 118,564,278 | 1,508,655,286 | 12.7 |
| 64 | 244,910,817 | 3,866,896,636 | 15.8 |

Per further token the Rust guest takes 3.05 M cycles at first (13.5 per multiply-add, all of the
step included) and 3.9 M for tokens 33 to 64; the Rattle run takes 29.5 M and 73.7 M. Two
differences beside the emulator: rustc's release build does not check arithmetic for overflow,
while Rattle's Rust dialect does (the `jo` after every addition); and the guest compiler turns
the inner product into a few MIPS instructions per element, while the emulator pays for each x86
instruction's operands at run time.

![Cycles of the whole run](figures/transformer-rattle-vs-rust.svg)

## 9. Prove and verify

### One GPU

One RTX 5090, compressed proofs (one constant-size STARK proof), the GPU prover built for a
later Ziren revision (`ee571871a`) with the host and guest pinned to that revision for these
runs; the commands are those of the walkthrough's GPU section with `--input` and `--expect`.
The Rust guest has 9.9 M more cycles at that revision than at the one of section 8.

```console
$ ZKM_PROVER=cuda cargo run --release -p prove-rattle -- --elf rattle/transformer/transformer-o3 --input in-32.bin --expect py-32.out --prove compressed
x86-64 executable   sha256 9afac4579c1956748f25c856f72a88b1391804f0c03da56717309b7c7d9d0bd7
standard input      sha256 846f11fa9754d9e923c779a2f83ed1c5210089778f6692faa8c89652f5562019  (292658 bytes)
exit status         0
standard output     16-bit words [432, 383, 286, 261, 376, 298, 315, 421, 395, 317, 426, 338, 401, 396, 267, 337, 410, 408, 419, 292, 411, 322, 265, 282, 295, 433, 426, 385, 328, 432, 358, 394]
x86 instructions    105549542
zkVM cycles         1508655286  (14.3 per x86 instruction)
checked             the output equals py-32.out
guest verifying key 0x003fabe47ebc53617b4128fcdbd9f1f3f55f0193a8b9e1c5f698a2f6178df6ea
proof kind          compressed
proving time        68.9 s
verified            yes, in 0.06 s, with the public values above
saved               proof.bin  (270651 bytes)
```

| program | generated tokens | Ziren cycles | proving time | verification | proof |
|---|---|---|---|---|---|
| Rattle O3 on the emulator | 1 | 152,635,042 | 8.2 s | 0.04 s | 270,589 bytes |
| Rattle O3 on the emulator | 8 | 379,038,574 | 17.8 s | 0.04 s | 270,603 bytes |
| Rattle O3 on the emulator | 32 | 1,508,655,286 | 67.8 s | 0.05 s | 270,651 bytes |
| Rattle O3 on the emulator | 64 | 3,866,896,636 | 171.9 s | 0.05 s | 270,715 bytes |
| Rust guest | 1 | 24,817,918 | 2.8 s | 0.04 s | 270,549 bytes |
| Rust guest | 8 | 46,600,537 | 4.4 s | 0.04 s | 270,563 bytes |
| Rust guest | 32 | 128,442,555 | 9.9 s | 0.05 s | 270,611 bytes |
| Rust guest | 64 | 254,791,466 | 18.2 s | 0.05 s | 270,675 bytes |

Each row is the faster of the runs in `data/transformer-proofs.csv` after one warm-up proof; the
other run of 1, 8 and 32 tokens took 9.5 s, 19.3 s and 68.9 s (the one printed above). The
server's CPUs were shared with other jobs, the CPU proof below among them, and the same held for
both guests. The prover's log shows no retried GPU allocation. Every proof was verified with the public values of the executor run: the two hashes, status 0,
the instruction count and the tokens.

The outputs of these runs are in [logs/transformer-execute.txt](../logs/transformer-execute.txt),
[logs/transformer-prove.txt](../logs/transformer-prove.txt) and
[logs/transformer-agreement.txt](../logs/transformer-agreement.txt).

![Proving time](figures/transformer-proving-time.svg)

### CPU

One CPU proof of the smallest case, one generated token, with Ziren `2cfde11b5`, 16 threads,
one shard at a time and a 64 GB memory cap, on a server that other jobs were using:

```console
$ SHARD_BATCH_SIZE=1 TRACE_GEN_WORKERS=1 RECORDS_AND_TRACES_CHANNEL_CAPACITY=1 ZKM_PROVER=cpu cargo run --release -p prove-rattle -- --elf rattle/transformer/transformer-o3 --input in-1.bin --expect py-1.out --prove compressed
x86-64 executable   sha256 9afac4579c1956748f25c856f72a88b1391804f0c03da56717309b7c7d9d0bd7
standard input      sha256 08aa1cf1e0b30ae87fcb162d4b5bdc4e12ebfd73bf060e46f4d3b11be6e4ef9e  (292658 bytes)
exit status         0
standard output     16-bit words [432]
x86 instructions    12666573
zkVM cycles         152635042  (12.1 per x86 instruction)
executor time       0.81 s
checked             the output equals py-1.out
guest verifying key 0x007ffede800f3ae3716f6a720b009b3034a0a3e68bd446f7f5adadb4e352b713
proof kind          compressed
proving time        2047.4 s
verified            yes, in 0.02 s, with the public values above
saved               proof.bin  (270589 bytes)
```

34 minutes for 152.6 M cycles in 23 shards (41 minutes in an earlier run on the busier server), against 8.2 s on the GPU. Longer runs were not
proved on the CPU.

## 10. Limits

- The executables are built with `--unproved`: Rattle checked no proof for them. What the proof
  says is that the emulator, given this executable and this input, produced these tokens; that
  the tokens are those of the integer model follows from the tests against `ml/llm.py`, not from
  a theorem.
- The integer model is not the float model: 98.8% of next tokens agree for these prompts, and
  free-running text separates after 13 to 61 tokens for 5 of 8 prompts.
- One model was run: 260 thousand parameters. The next size of the same family (15 M
  parameters, 60 MB) does not fit as it is: its input is above the 32 MiB that ran, reading it
  would cost about 4 G cycles at 71 M per MiB, and one token needs about 60 times the
  multiply-adds. It was not downloaded.
- Decoding is greedy; there is no sampling, since the guest has no randomness.
- The loop form of the emulator matches the instruction sequence that this compiler version
  writes for this source. Another compiler version or another way to write the loop falls back to
  single instructions, which is correct but about 8 times slower.
