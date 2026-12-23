//! The forward step of the llama2.c transformer in integers, and greedy decoding with it.
//!
//! This file is compiled twice: by the Rattle compiler as a module of `rattle/transformer`, and
//! by rustc as a module of the zkVM guest `rust-transformer`. `ml/llm.py` has the same
//! arithmetic in Python, and the three give the same tokens.
//!
//! Numbers. An activation is a fixed-point number with 16 fraction bits in an `i32`; a sum is
//! an `i64`. A weight matrix is stored row by row as signed bytes with one multiplier per row:
//! row `r` of `W` stands for `w8[r] * m[r] / 2^24`. A shift right rounds down, and the two
//! divisions have a positive divisor.
//!
//! Model file, every word 32 bits and least significant byte first:
//!
//! | part | size |
//! |---|---|
//! | header | 16 words: magic, dim, hidden, layers, heads, key heads, vocabulary, positions, 2^16 / sqrt(head), table words, weight bytes, 5 zeros |
//! | tables | row multipliers of the embedding; for each layer: gains of the first norm, multipliers of `wq`, `wk`, `wv`, `wo`, gains of the second norm, multipliers of `w1`, `w2`, `w3`; gains of the last norm; cos and sin of each position and pair |
//! | weights | the embedding; for each layer `wq`, `wk`, `wv`, `wo`, `w1`, `w2`, `w3` |
//!
//! The embedding is also the classifier, as in the checkpoints that llama2.c trains.

use crate::tables::{EXP2, SIG};

const Q: u32 = 16;
const ONE: i64 = 1 << 16;
const S: u32 = 24;
const EPS: u64 = 42950;
const LOG2E: i64 = 94548;
const MAGIC: u32 = 0x4D4C5452;
const HEADER: usize = 64;

pub const DONE: u8 = 0;
pub const INVALID: u8 = 2;

/// Where the tables (in words) and the weights (in bytes) of one layer start.
struct Layer {
    rms_att: usize,
    wq_m: usize,
    wk_m: usize,
    wv_m: usize,
    wo_m: usize,
    rms_ffn: usize,
    w1_m: usize,
    w2_m: usize,
    w3_m: usize,
    wq: usize,
    wk: usize,
    wv: usize,
    wo: usize,
    w1: usize,
    w2: usize,
    w3: usize,
}

fn word(bytes: &[u8], at: usize) -> u32 {
    (bytes[at] as u32) | ((bytes[at + 1] as u32) << 8) | ((bytes[at + 2] as u32) << 16) | ((bytes[at + 3] as u32) << 24)
}

/// `y[r] = (sum over c of w[r][c] * x[c]) * m[r] >> 24`, for the matrix whose rows of
/// `x.len()` signed bytes are `weights`.
fn apply(weights: &[u8], multipliers: &[i32], x: &[i32], y: &mut [i32]) {
    let columns = x.len();
    let mut r: usize = 0;
    let mut at: usize = 0;
    while r < y.len() {
        let row = &weights[at..at + columns];
        let mut sum: i64 = 0;
        let mut c: usize = 0;
        while c < columns {
            sum += (row[c] as i8 as i64) * (x[c] as i64);
            c += 1;
        }
        y[r] = ((sum * (multipliers[r] as i64)) >> S) as i32;
        at += columns;
        r += 1;
    }
}

/// The largest `r` with `r * r <= n`.
fn isqrt(mut n: u64) -> u64 {
    let mut result: u64 = 0;
    let mut bit: u64 = 1 << 62;
    while bit > n {
        bit >>= 2;
    }
    while bit != 0 {
        if n >= result + bit {
            n -= result + bit;
            result = (result >> 1) + bit;
        } else {
            result >>= 1;
        }
        bit >>= 2;
    }
    result
}

/// `y[i] = x[i] * gain[i] / sqrt(mean of x^2 + 10^-5)`.
fn rmsnorm(x: &[i32], gain: &[i32], y: &mut [i32]) {
    let mut squares: u64 = 0;
    let mut i: usize = 0;
    while i < x.len() {
        let v = x[i] as i64;
        squares += (v * v) as u64;
        i += 1;
    }
    let root = isqrt(squares / (x.len() as u64) + EPS);
    let inverse = ((1u64 << 32) / root) as i64;
    i = 0;
    while i < x.len() {
        let scaled = ((x[i] as i64) * (gain[i] as i64)) >> Q;
        y[i] = ((scaled * inverse) >> Q) as i32;
        i += 1;
    }
}

/// Rotates each pair `(v[2j], v[2j+1])` of every head by the angle whose cos and sin are
/// `rope[2j]` and `rope[2j+1]`.
fn rotate(v: &mut [i32], rope: &[i32]) {
    let head = rope.len();
    let mut at: usize = 0;
    while at < v.len() {
        let mut j: usize = 0;
        while j < head {
            let a = v[at + j] as i64;
            let b = v[at + j + 1] as i64;
            let cos = rope[j] as i64;
            let sin = rope[j + 1] as i64;
            v[at + j] = ((a * cos - b * sin) >> Q) as i32;
            v[at + j + 1] = ((a * sin + b * cos) >> Q) as i32;
            j += 2;
        }
        at += head;
    }
}

/// `e^-d` for `d >= 0`, by `2^-t = 2^-floor(t) * 2^-frac(t)` with a table of 256 fractions.
fn exp_neg(d: i64) -> i64 {
    let t = (d * LOG2E) >> Q;
    let whole = t >> Q;
    if whole >= 32 {
        return 0;
    }
    EXP2[((t >> 8) & 255) as usize] >> (whole as u32)
}

/// `x / (1 + e^-x)`, with the logistic function read from a table of step 1/32 on [-8, 8] and
/// interpolated linearly.
fn silu(x: i64) -> i64 {
    let s = if x >= 8 * ONE {
        ONE
    } else if x < -8 * ONE {
        0
    } else {
        let u = x + 8 * ONE;
        let i = (u >> 11) as usize;
        let f = u & 2047;
        SIG[i] + (((SIG[i + 1] - SIG[i]) * f) >> 11)
    };
    (x * s) >> Q
}

/// `a / b` rounded down, for `b > 0`.
fn floor_div(a: i64, b: i64) -> i64 {
    if a >= 0 {
        a / b
    } else {
        -((b - 1 - a) / b)
    }
}

/// Reads the model and the prompt from `input`, runs the prompt, and appends to `output` each
/// generated token: the first index of the largest logit, which is also the next input token.
pub fn run(input: &[u8], output: &mut Vec<u8>) -> u8 {
    if input.len() < HEADER + 8 || word(input, 0) != MAGIC {
        return INVALID;
    }
    let dim = word(input, 4) as usize;
    let hidden = word(input, 8) as usize;
    let layer_count = word(input, 12) as usize;
    let heads = word(input, 16) as usize;
    let kv_heads = word(input, 20) as usize;
    let vocabulary = word(input, 24) as usize;
    let positions = word(input, 28) as usize;
    let att_scale = word(input, 32) as i64;
    let table_words = word(input, 36) as usize;
    let weight_bytes = word(input, 40) as usize;
    let limit: usize = 1 << 16;
    if dim == 0 || dim > limit || hidden == 0 || hidden > limit || layer_count > 256 || vocabulary == 0
        || vocabulary > limit || positions == 0 || positions > limit || heads == 0 || kv_heads == 0
    {
        return INVALID;
    }
    if dim % heads != 0 || heads % kv_heads != 0 || (dim / heads) % 2 != 0 {
        return INVALID;
    }
    let head = dim / heads;
    let kv_dim = head * kv_heads;
    let repeat = heads / kv_heads;
    let layer_words = (5 * dim + 2 * kv_dim + 2 * hidden) as u64;
    let layer_bytes = (2 * dim * dim + 2 * kv_dim * dim) as u64 + 3 * (hidden as u64) * (dim as u64);
    let need_words = (vocabulary + dim + positions * head) as u64 + (layer_count as u64) * layer_words;
    let need_bytes = (vocabulary as u64) * (dim as u64) + (layer_count as u64) * layer_bytes;
    if table_words as u64 != need_words || weight_bytes as u64 != need_bytes {
        return INVALID;
    }
    let base = HEADER + 4 * table_words;
    let trailer = (base as u64) + need_bytes;
    if (input.len() as u64) < trailer + 8 {
        return INVALID;
    }
    let trailer = trailer as usize;
    let prompt_count = word(input, trailer) as usize;
    let count = word(input, trailer + 4) as usize;
    if prompt_count == 0 || count == 0 || prompt_count > positions || count > positions {
        return INVALID;
    }
    let steps = prompt_count + count - 1;
    if steps > positions || input.len() != trailer + 8 + 2 * prompt_count {
        return INVALID;
    }
    let prompt = &input[trailer + 8..];
    let mut i: usize = 0;
    while i < prompt_count {
        if ((prompt[2 * i] as usize) | ((prompt[2 * i + 1] as usize) << 8)) >= vocabulary {
            return INVALID;
        }
        i += 1;
    }

    let mut tables: Vec<i32> = Vec::with_capacity(table_words);
    i = 0;
    while i < table_words {
        tables.push(word(input, HEADER + 4 * i) as i32);
        i += 1;
    }

    let mut layers: Vec<Layer> = Vec::with_capacity(layer_count);
    let mut w = vocabulary;
    let mut b = base + vocabulary * dim;
    i = 0;
    while i < layer_count {
        let rms_att = w;
        let wq_m = rms_att + dim;
        let wk_m = wq_m + dim;
        let wv_m = wk_m + kv_dim;
        let wo_m = wv_m + kv_dim;
        let rms_ffn = wo_m + dim;
        let w1_m = rms_ffn + dim;
        let w2_m = w1_m + hidden;
        let w3_m = w2_m + dim;
        w = w3_m + hidden;
        let wq = b;
        let wk = wq + dim * dim;
        let wv = wk + kv_dim * dim;
        let wo = wv + kv_dim * dim;
        let w1 = wo + dim * dim;
        let w2 = w1 + hidden * dim;
        let w3 = w2 + dim * hidden;
        b = w3 + hidden * dim;
        layers.push(Layer { rms_att, wq_m, wk_m, wv_m, wo_m, rms_ffn, w1_m, w2_m, w3_m, wq, wk, wv, wo, w1, w2, w3 });
        i += 1;
    }
    let rms_final = w;
    let rope_at = w + dim;

    let mut x: Vec<i32> = vec![0; dim];
    let mut xb: Vec<i32> = vec![0; dim];
    let mut q: Vec<i32> = vec![0; dim];
    let mut att: Vec<i32> = vec![0; dim];
    let mut delta: Vec<i32> = vec![0; dim];
    let mut h1: Vec<i32> = vec![0; hidden];
    let mut h3: Vec<i32> = vec![0; hidden];
    let mut keys: Vec<i32> = vec![0; layer_count * steps * kv_dim];
    let mut values: Vec<i32> = vec![0; layer_count * steps * kv_dim];
    let mut scores: Vec<i64> = vec![0; steps];
    let mut sums: Vec<i64> = vec![0; head];
    let mut logits: Vec<i32> = vec![0; vocabulary];

    let mut token: usize = 0;
    let mut pos: usize = 0;
    while pos < steps {
        if pos < prompt_count {
            token = (prompt[2 * pos] as usize) | ((prompt[2 * pos + 1] as usize) << 8);
        }
        let multiplier = tables[token] as i64;
        let row = &input[base + token * dim..base + (token + 1) * dim];
        i = 0;
        while i < dim {
            x[i] = (((row[i] as i8 as i64) * multiplier) >> (S - Q)) as i32;
            i += 1;
        }
        let rope = &tables[rope_at + pos * head..rope_at + (pos + 1) * head];

        let mut l: usize = 0;
        while l < layer_count {
            let layer = &layers[l];
            rmsnorm(&x, &tables[layer.rms_att..layer.rms_att + dim], &mut xb);
            apply(&input[layer.wq..layer.wq + dim * dim], &tables[layer.wq_m..layer.wq_m + dim], &xb, &mut q);
            let cache = (l * steps + pos) * kv_dim;
            apply(
                &input[layer.wk..layer.wk + kv_dim * dim],
                &tables[layer.wk_m..layer.wk_m + kv_dim],
                &xb,
                &mut keys[cache..cache + kv_dim],
            );
            apply(
                &input[layer.wv..layer.wv + kv_dim * dim],
                &tables[layer.wv_m..layer.wv_m + kv_dim],
                &xb,
                &mut values[cache..cache + kv_dim],
            );
            rotate(&mut q, rope);
            rotate(&mut keys[cache..cache + kv_dim], rope);

            let mut h: usize = 0;
            while h < heads {
                let group = (h / repeat) * head;
                let query = &q[h * head..(h + 1) * head];
                let mut top: i64 = 0;
                let mut t: usize = 0;
                while t <= pos {
                    let at = (l * steps + t) * kv_dim + group;
                    let key = &keys[at..at + head];
                    let mut dot: i64 = 0;
                    i = 0;
                    while i < head {
                        dot += (query[i] as i64) * (key[i] as i64);
                        i += 1;
                    }
                    let score = ((dot >> Q) * att_scale) >> Q;
                    scores[t] = score;
                    if t == 0 || score > top {
                        top = score;
                    }
                    t += 1;
                }
                let mut total: i64 = 0;
                i = 0;
                while i < head {
                    sums[i] = 0;
                    i += 1;
                }
                t = 0;
                while t <= pos {
                    let e = exp_neg(top - scores[t]);
                    total += e;
                    let at = (l * steps + t) * kv_dim + group;
                    let value = &values[at..at + head];
                    i = 0;
                    while i < head {
                        sums[i] += e * (value[i] as i64);
                        i += 1;
                    }
                    t += 1;
                }
                i = 0;
                while i < head {
                    att[h * head + i] = floor_div(sums[i], total) as i32;
                    i += 1;
                }
                h += 1;
            }
            apply(&input[layer.wo..layer.wo + dim * dim], &tables[layer.wo_m..layer.wo_m + dim], &att, &mut delta);
            i = 0;
            while i < dim {
                x[i] += delta[i];
                i += 1;
            }

            rmsnorm(&x, &tables[layer.rms_ffn..layer.rms_ffn + dim], &mut xb);
            apply(&input[layer.w1..layer.w1 + hidden * dim], &tables[layer.w1_m..layer.w1_m + hidden], &xb, &mut h1);
            apply(&input[layer.w3..layer.w3 + hidden * dim], &tables[layer.w3_m..layer.w3_m + hidden], &xb, &mut h3);
            i = 0;
            while i < hidden {
                h1[i] = ((silu(h1[i] as i64) * (h3[i] as i64)) >> Q) as i32;
                i += 1;
            }
            apply(&input[layer.w2..layer.w2 + dim * hidden], &tables[layer.w2_m..layer.w2_m + dim], &h1, &mut delta);
            i = 0;
            while i < dim {
                x[i] += delta[i];
                i += 1;
            }
            l += 1;
        }

        if pos + 1 >= prompt_count {
            rmsnorm(&x, &tables[rms_final..rms_final + dim], &mut xb);
            apply(&input[base..base + vocabulary * dim], &tables[..vocabulary], &xb, &mut logits);
            token = 0;
            i = 1;
            while i < vocabulary {
                if logits[i] > logits[token] {
                    token = i;
                }
                i += 1;
            }
            output.push(token as u8);
            output.push((token >> 8) as u8);
        }
        pos += 1;
    }
    DONE
}
