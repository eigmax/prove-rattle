"""The llama2.c transformer twice: in float32 as the checkpoint defines it, and in integers.

The integer model is the specification of the Rattle program in rattle/transformer and of the Rust
guest in rust-transformer: all three give the same tokens, bit for bit.

Integer scheme. Activations are signed fixed-point numbers with 16 fraction bits (Q16) held in 32
bits; sums are held in 64 bits. A weight matrix is stored row by row as signed bytes with one
multiplier per row: row r of W is approximately w8[r] * m[r] / 2^S. Shifts are arithmetic (they
round down) and the two divisions have a positive divisor.
"""

import math
import struct

import numpy as np

Q = 16
ONE = 1 << Q
S = 24
EPS = 42950
LOG2E = 94548
MAGIC = 0x4D4C5452
HEADER_WORDS = 16

EXP2 = [int(round(ONE * 2.0 ** (-i / 256.0))) for i in range(256)]
SIG = [int(round(ONE / (1.0 + math.exp(8.0 - i / 32.0)))) for i in range(513)]


class Config:
    def __init__(self, dim, hidden, n_layers, n_heads, n_kv_heads, vocab, seq_len):
        self.dim, self.hidden, self.n_layers = dim, hidden, n_layers
        self.n_heads, self.n_kv_heads, self.vocab, self.seq_len = n_heads, n_kv_heads, vocab, seq_len
        self.head = dim // n_heads
        self.kv_dim = self.head * n_kv_heads
        self.rep = n_heads // n_kv_heads

    def matrices(self):
        """Name, rows and columns of each weight matrix of one layer, in file order."""
        d, k, h = self.dim, self.kv_dim, self.hidden
        return [("wq", d, d), ("wk", k, d), ("wv", k, d), ("wo", d, d), ("w1", h, d), ("w2", d, h), ("w3", h, d)]

    def multiply_adds(self):
        """Multiply-adds of one forward step in the weight matrices, without and with the classifier."""
        layer = sum(rows * cols for _, rows, cols in self.matrices())
        return self.n_layers * layer, self.n_layers * layer + self.vocab * self.dim


def load_checkpoint(path):
    """Reads a llama2.c checkpoint: the configuration and the float32 tensors by name."""
    with open(path, "rb") as f:
        data = f.read()
    dim, hidden, n_layers, n_heads, n_kv_heads, vocab, seq_len = struct.unpack("<7i", data[:28])
    if vocab < 0:
        raise ValueError("a checkpoint with a separate classifier is not supported")
    c = Config(dim, hidden, n_layers, n_heads, n_kv_heads, vocab, seq_len)
    pos = 28

    def take(*shape):
        nonlocal pos
        n = int(np.prod(shape))
        a = np.frombuffer(data, dtype="<f4", count=n, offset=pos).reshape(shape).astype(np.float32)
        pos += 4 * n
        return a

    w = {}
    L = n_layers
    w["emb"] = take(vocab, dim)
    w["rms_att"] = take(L, dim)
    w["wq"] = take(L, dim, dim)
    w["wk"] = take(L, c.kv_dim, dim)
    w["wv"] = take(L, c.kv_dim, dim)
    w["wo"] = take(L, dim, dim)
    w["rms_ffn"] = take(L, dim)
    w["w1"] = take(L, hidden, dim)
    w["w2"] = take(L, dim, hidden)
    w["w3"] = take(L, hidden, dim)
    w["rms_final"] = take(dim)
    return c, w


class FloatModel:
    """The forward step of llama2.c's run.c in float32, with a key and value cache."""

    def __init__(self, c, w):
        self.c, self.w = c, w
        self.keys = [[] for _ in range(c.n_layers)]
        self.values = [[] for _ in range(c.n_layers)]
        self.pos = 0

    @staticmethod
    def rmsnorm(x, g):
        ss = np.float32(np.sum(x * x, dtype=np.float32) / np.float32(x.size) + np.float32(1e-5))
        return (g * (x / np.sqrt(ss))).astype(np.float32)

    def step(self, token, classify=True):
        c, w = self.c, self.w
        x = w["emb"][token].copy()
        hs = c.head
        j = np.arange(hs // 2, dtype=np.float32)
        angle = np.float32(self.pos) * (1.0 / np.power(np.float32(10000.0), 2 * j / np.float32(hs))).astype(np.float32)
        cos, sin = np.cos(angle).astype(np.float32), np.sin(angle).astype(np.float32)

        def rotate(v):
            v = v.reshape(-1, hs // 2, 2)
            a, b = v[:, :, 0], v[:, :, 1]
            return np.stack([a * cos - b * sin, a * sin + b * cos], axis=2).reshape(-1).astype(np.float32)

        for l in range(c.n_layers):
            xb = self.rmsnorm(x, w["rms_att"][l])
            q = rotate(w["wq"][l] @ xb).reshape(c.n_heads, hs)
            self.keys[l].append(rotate(w["wk"][l] @ xb).reshape(c.n_kv_heads, hs))
            self.values[l].append((w["wv"][l] @ xb).reshape(c.n_kv_heads, hs))
            keys, values = np.stack(self.keys[l]), np.stack(self.values[l])
            out = np.zeros((c.n_heads, hs), dtype=np.float32)
            for h in range(c.n_heads):
                g = h // c.rep
                att = (keys[:, g, :] @ q[h]) / np.float32(math.sqrt(hs))
                att = np.exp(att - att.max())
                att = att / att.sum()
                out[h] = att @ values[:, g, :]
            x = x + w["wo"][l] @ out.reshape(-1)
            xb = self.rmsnorm(x, w["rms_ffn"][l])
            h1 = w["w1"][l] @ xb
            h1 = h1 * (1.0 / (1.0 + np.exp(-h1)))
            x = (x + w["w2"][l] @ (h1 * (w["w3"][l] @ xb))).astype(np.float32)
        self.pos += 1
        if not classify:
            return None
        return w["emb"] @ self.rmsnorm(x, w["rms_final"])


def quantize_rows(a):
    """Signed bytes and one multiplier per row with a[r] ~ w8[r] * m[r] / 2^S."""
    peak = np.abs(a).max(axis=1).astype(np.float64)
    scale = np.where(peak > 0, peak / 127.0, 1.0)
    w8 = np.clip(np.rint(a / scale[:, None]), -127, 127).astype(np.int8)
    m = np.rint(scale * (1 << S)).astype(np.int64)
    m[peak == 0] = 0
    assert m.max() < 1 << 31
    return w8, m.astype(np.int32)


def rope_table(c, positions):
    """cos and sin of position * 10000^(-2j/head) in Q16, for each position and pair j."""
    t = np.zeros((positions, c.head // 2, 2), dtype=np.int32)
    for p in range(positions):
        for j in range(c.head // 2):
            angle = p / (10000.0 ** (2 * j / c.head))
            t[p, j, 0] = int(round(math.cos(angle) * ONE))
            t[p, j, 1] = int(round(math.sin(angle) * ONE))
    return t


def convert(c, w, positions):
    """The integer model file: a header, every 32-bit table, then every weight byte."""
    words, weights = [], []

    def matrix(a):
        w8, m = quantize_rows(a)
        words.append(m)
        weights.append(w8.reshape(-1))

    def gains(g):
        words.append(np.rint(g.astype(np.float64) * ONE).astype(np.int32))

    matrix(w["emb"])
    for l in range(c.n_layers):
        gains(w["rms_att"][l])
        for name in ("wq", "wk", "wv", "wo"):
            matrix(w[name][l])
        gains(w["rms_ffn"][l])
        for name in ("w1", "w2", "w3"):
            matrix(w[name][l])
    gains(w["rms_final"])
    words.append(rope_table(c, positions).reshape(-1))
    words = np.concatenate(words).astype("<i4")
    weights = np.concatenate(weights).astype(np.int8)
    att_scale = int(round(ONE / math.sqrt(c.head)))
    header = [MAGIC, c.dim, c.hidden, c.n_layers, c.n_heads, c.n_kv_heads, c.vocab, positions, att_scale,
              len(words), len(weights), 0, 0, 0, 0, 0]
    return struct.pack("<16I", *header) + words.tobytes() + weights.tobytes()


def run_input(model, prompt, generate):
    """Standard input of the program: the model file, the two counts, the prompt tokens."""
    return model + struct.pack("<2I", len(prompt), generate) + struct.pack("<%dH" % len(prompt), *prompt)


def isqrt(n):
    """The integer square root, by the loop that the Rattle and Rust programs run."""
    result, bit = 0, 1 << 62
    while bit > n:
        bit >>= 2
    while bit != 0:
        if n >= result + bit:
            n -= result + bit
            result = (result >> 1) + bit
        else:
            result >>= 1
        bit >>= 2
    return result


def exp_neg(d):
    """exp(-d) in Q16 for d >= 0 in Q16."""
    t = (d * LOG2E) >> Q
    n = t >> Q
    if n >= 32:
        return 0
    return EXP2[(t >> 8) & 255] >> n


def silu(x):
    if x >= 8 * ONE:
        s = ONE
    elif x < -8 * ONE:
        s = 0
    else:
        u = x + 8 * ONE
        i, f = u >> 11, u & 2047
        s = SIG[i] + (((SIG[i + 1] - SIG[i]) * f) >> 11)
    return (x * s) >> Q


def floor_div(a, b):
    return a // b if a >= 0 else -((b - 1 - a) // b)


class IntModel:
    """The integer forward step, on the bytes of a model file. Python integers do not overflow, so
    every value that the programs hold in 32 or 64 bits is checked to fit."""

    def __init__(self, model):
        h = struct.unpack("<16I", model[:64])
        assert h[0] == MAGIC
        (self.dim, self.hidden, self.n_layers, self.n_heads, self.n_kv_heads, self.vocab, self.positions,
         self.att_scale, n_words, n_weights) = h[1:11]
        c = Config(self.dim, self.hidden, self.n_layers, self.n_heads, self.n_kv_heads, self.vocab, self.positions)
        self.c = c
        assert len(model) == 64 + 4 * n_words + n_weights
        words = np.frombuffer(model, dtype="<i4", count=n_words, offset=64).astype(np.int64)
        weights = np.frombuffer(model, dtype=np.int8, count=n_weights, offset=64 + 4 * n_words).astype(np.int64)
        wp, bp = 0, 0

        def table(n):
            nonlocal wp
            wp += n
            return words[wp - n:wp]

        def matrix(rows, cols):
            nonlocal bp
            m = table(rows)
            bp += rows * cols
            return weights[bp - rows * cols:bp].reshape(rows, cols), m

        self.emb = matrix(c.vocab, c.dim)
        self.layers = []
        for _ in range(c.n_layers):
            layer = {"rms_att": table(c.dim)}
            for name, rows, cols in c.matrices()[:4]:
                layer[name] = matrix(rows, cols)
            layer["rms_ffn"] = table(c.dim)
            for name, rows, cols in c.matrices()[4:]:
                layer[name] = matrix(rows, cols)
            self.layers.append(layer)
        self.rms_final = table(c.dim)
        self.rope = table(self.positions * c.head).reshape(self.positions, c.head // 2, 2)
        assert wp == n_words and bp == n_weights
        self.keys = [[] for _ in range(c.n_layers)]
        self.values = [[] for _ in range(c.n_layers)]
        self.pos = 0

    @staticmethod
    def fits32(a):
        assert np.all(np.abs(a) < 1 << 31)
        return a

    def apply(self, wm, x):
        w8, m = wm
        acc = w8 @ x
        assert np.all(np.abs(acc.astype(object) * m.astype(object)) < 1 << 63)
        return self.fits32((acc * m) >> S)

    def rmsnorm(self, x, g):
        ss = int(np.sum(x.astype(object) ** 2))
        assert ss < 1 << 63
        r = isqrt(ss // x.size + EPS)
        inv = (1 << 32) // r
        t = (x * g) >> Q
        assert np.all(np.abs(t.astype(object) * inv) < 1 << 63)
        return self.fits32((t * inv) >> Q)

    def rotate(self, v):
        v = v.reshape(-1, self.c.head // 2, 2)
        a, b = v[:, :, 0], v[:, :, 1]
        cos, sin = self.rope[self.pos, :, 0], self.rope[self.pos, :, 1]
        return np.stack([(a * cos - b * sin) >> Q, (a * sin + b * cos) >> Q], axis=2).reshape(-1)

    def step(self, token, classify=True):
        c = self.c
        w8, m = self.emb
        x = (w8[token] * m[token]) >> (S - Q)
        hs = c.head
        for l, layer in enumerate(self.layers):
            xb = self.rmsnorm(x, layer["rms_att"])
            q = self.rotate(self.apply(layer["wq"], xb)).reshape(c.n_heads, hs)
            self.keys[l].append(self.rotate(self.apply(layer["wk"], xb)).reshape(c.n_kv_heads, hs))
            self.values[l].append(self.apply(layer["wv"], xb).reshape(c.n_kv_heads, hs))
            out = np.zeros((c.n_heads, hs), dtype=np.int64)
            for h in range(c.n_heads):
                g = h // c.rep
                scores = [((int(np.dot(k[g], q[h])) >> Q) * self.att_scale) >> Q for k in self.keys[l]]
                top = max(scores)
                e = [exp_neg(top - s) for s in scores]
                den = sum(e)
                for i in range(hs):
                    num = sum(e[t] * int(self.values[l][t][g, i]) for t in range(len(e)))
                    assert abs(num) < 1 << 63
                    out[h, i] = floor_div(num, den)
            x = self.fits32(x + self.apply(layer["wo"], out.reshape(-1)))
            xb = self.rmsnorm(x, layer["rms_ffn"])
            h1 = self.apply(layer["w1"], xb)
            h3 = self.apply(layer["w3"], xb)
            hh = np.array([(silu(int(a)) * int(b)) >> Q for a, b in zip(h1, h3)], dtype=np.int64)
            x = self.fits32(x + self.apply(layer["w2"], self.fits32(hh)))
        self.pos += 1
        if not classify:
            return None
        return self.apply(self.emb, self.rmsnorm(x, self.rms_final))


def generate(model, prompt, count):
    """Feeds the prompt, then `count` times takes the first largest logit and feeds it back."""
    out = []
    logits = None
    for i, token in enumerate(prompt):
        logits = model.step(token, i + 1 == len(prompt))
    for i in range(count):
        token = int(np.argmax(logits))
        out.append(token)
        if i + 1 < count:
            logits = model.step(token)
    return out


class Tokenizer:
    """The vocabulary file of llama2.c and its encoder, which merges the best-scored pair."""

    def __init__(self, path, vocab):
        with open(path, "rb") as f:
            data = f.read()
        pos = 4
        self.pieces, self.scores = [], []
        for _ in range(vocab):
            score, n = struct.unpack("<fi", data[pos:pos + 8])
            self.pieces.append(data[pos + 8:pos + 8 + n])
            self.scores.append(score)
            pos += 8 + n
        self.index = {p: i for i, p in reversed(list(enumerate(self.pieces)))}

    def encode(self, text):
        tokens = [1]
        if text:
            tokens.append(self.index[b" "])
        for ch in text:
            b = ch.encode()
            if b in self.index:
                tokens.append(self.index[b])
            else:
                tokens.extend(x + 3 for x in b)
        while True:
            best, at = -1e10, -1
            for i in range(len(tokens) - 1):
                j = self.index.get(self.pieces[tokens[i]] + self.pieces[tokens[i + 1]])
                if j is not None and self.scores[j] > best:
                    best, at, new = self.scores[j], i, j
            if at < 0:
                return tokens
            tokens[at:at + 2] = [new]

    def decode(self, tokens, after_start=True):
        text = b""
        for t in tokens:
            piece = self.pieces[t]
            if after_start and piece[:1] == b" ":
                piece = piece[1:]
            after_start = t == 1
            text += piece
        return text.decode(errors="replace")
