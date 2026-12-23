#!/usr/bin/env python3
"""Draws the figures in docs/figures from the measurements in data/. It needs only Python 3."""

import csv
import math
import os

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
W, H, L, R, T, B = 720, 440, 90, 30, 30, 70
INK, GRID, BLUE, RED = "#222", "#ddd", "#1f6fb2", "#c0392b"


def rows(name):
    with open(os.path.join(ROOT, "data", name)) as f:
        return list(csv.DictReader(f))


def fit(xs, ys):
    """Least squares for y = a + b x."""
    n = len(xs)
    mx, my = sum(xs) / n, sum(ys) / n
    b = sum((x - mx) * (y - my) for x, y in zip(xs, ys)) / sum((x - mx) ** 2 for x in xs)
    return my - b * mx, b


def short(v):
    for limit, unit in ((1e9, "G"), (1e6, "M"), (1e3, "k")):
        if abs(v) >= limit:
            return f"{v / limit:g}{unit}"
    return f"{v:g}"


def frame(title, xlabel, ylabel):
    return [
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {W} {H}" font-family="sans-serif" font-size="13">',
        f'<rect width="{W}" height="{H}" fill="white"/>',
        f'<text x="{W / 2}" y="18" text-anchor="middle" font-size="15" fill="{INK}">{title}</text>',
        f'<text x="{(L + W - R) / 2}" y="{H - 18}" text-anchor="middle" fill="{INK}">{xlabel}</text>',
        f'<text x="20" y="{(T + H - B) / 2}" text-anchor="middle" fill="{INK}" transform="rotate(-90 20 {(T + H - B) / 2})">{ylabel}</text>',
    ]


def save(name, parts):
    path = os.path.join(ROOT, "docs", "figures", name)
    with open(path, "w") as f:
        f.write("\n".join(parts + ["</svg>"]) + "\n")
    print("wrote", os.path.relpath(path, ROOT))


def scatter(name, title, xlabel, ylabel, series, lines=(), log=False, notes=(), connect=False, legend=170, legend_at=None):
    """series: (label, colour, [(x, y, point label)]). lines: (colour, a, b) for y = a + b x. The legend is at the
    bottom right, `legend` wide, or with its first row at `legend_at`."""
    tx = (lambda v: math.log10(v)) if log else (lambda v: v)
    points = [p for _, _, ps in series for p in ps]
    xs, ys = [tx(p[0]) for p in points], [tx(p[1]) for p in points]
    x0, x1 = (math.floor(min(xs)), math.ceil(max(xs))) if log else (0, max(xs) * 1.08)
    y0, y1 = (math.floor(min(ys)), math.ceil(max(ys))) if log else (0, max(ys) * 1.12)
    px = lambda v: L + (tx(v) - x0) / (x1 - x0) * (W - L - R)
    py = lambda v: H - B - (tx(v) - y0) / (y1 - y0) * (H - T - B)
    ticks = lambda a, b: [10.0**k for k in range(int(a), int(b) + 1)] if log else [a + (b - a) * i / 5 for i in range(6)]
    parts = frame(title, xlabel, ylabel)
    for v in ticks(x0, x1):
        parts.append(f'<line x1="{px(v):.1f}" y1="{T}" x2="{px(v):.1f}" y2="{H - B}" stroke="{GRID}"/>')
        parts.append(f'<text x="{px(v):.1f}" y="{H - B + 18}" text-anchor="middle" fill="{INK}">{short(v)}</text>')
    for v in ticks(y0, y1):
        parts.append(f'<line x1="{L}" y1="{py(v):.1f}" x2="{W - R}" y2="{py(v):.1f}" stroke="{GRID}"/>')
        parts.append(f'<text x="{L - 8}" y="{py(v) + 4:.1f}" text-anchor="end" fill="{INK}">{short(v)}</text>')
    parts.append(f'<rect x="{L}" y="{T}" width="{W - L - R}" height="{H - T - B}" fill="none" stroke="{INK}"/>')
    lo, hi = min(p[0] for p in points), max(p[0] for p in points)
    for colour, a, b in lines:
        steps = [lo * (hi / lo) ** (i / 60) for i in range(61)] if log else [lo + (hi - lo) * i / 60 for i in range(61)]
        path = " ".join(f"{px(x):.1f},{py(max(a + b * x, 10.0**y0 if log else 0)):.1f}" for x in steps)
        parts.append(f'<polyline points="{path}" fill="none" stroke="{colour}" stroke-width="1.5"/>')
    for i, (label, colour, ps) in enumerate(series):
        if connect:
            path = " ".join(f"{px(x):.1f},{py(y):.1f}" for x, y, _ in ps)
            parts.append(f'<polyline points="{path}" fill="none" stroke="{colour}" stroke-width="1.5"/>')
        for x, y, text in ps:
            parts.append(f'<circle cx="{px(x):.1f}" cy="{py(y):.1f}" r="4" fill="{colour}"/>')
            if text and px(x) > W - R - 8 * len(text):
                parts.append(f'<text x="{px(x) - 8:.1f}" y="{py(y) - 8:.1f}" text-anchor="end" fill="{INK}" font-size="11">{text}</text>')
            elif text:
                parts.append(f'<text x="{px(x) + 7:.1f}" y="{py(y) + 14:.1f}" fill="{INK}" font-size="11">{text}</text>')
        if label:
            lx, ly = (legend_at[0], legend_at[1] + 18 * i) if legend_at else (W - R - legend, H - B - 20 - 18 * i)
            parts.append(f'<circle cx="{lx}" cy="{ly}" r="4" fill="{colour}"/>')
            parts.append(f'<text x="{lx + 10}" y="{ly + 4}" fill="{INK}">{label}</text>')
    for i, note in enumerate(notes):
        parts.append(f'<text x="{L + 12}" y="{T + 20 + 18 * i}" fill="{INK}">{note}</text>')
    save(name, parts)


def bars(name, title, ylabel, labels, values):
    top = max(values) * 1.15
    parts = frame(title, "", ylabel)
    for i in range(6):
        v = top * i / 5
        y = H - B - v / top * (H - T - B)
        parts.append(f'<line x1="{L}" y1="{y:.1f}" x2="{W - R}" y2="{y:.1f}" stroke="{GRID}"/>')
        parts.append(f'<text x="{L - 8}" y="{y + 4:.1f}" text-anchor="end" fill="{INK}">{v:.0f}</text>')
    slot = (W - L - R) / len(labels)
    for g, (label, v) in enumerate(zip(labels, values)):
        x = L + g * slot + slot * 0.2
        y = H - B - v / top * (H - T - B)
        parts.append(f'<rect x="{x:.1f}" y="{y:.1f}" width="{slot * 0.6:.1f}" height="{H - B - y:.1f}" fill="{BLUE}"/>')
        parts.append(f'<text x="{x + slot * 0.3:.1f}" y="{y - 4:.1f}" text-anchor="middle" font-size="11" fill="{INK}">{v:.0f}</text>')
        words = label.split(" ", 1)
        for k, word in enumerate(words):
            parts.append(f'<text x="{x + slot * 0.3:.1f}" y="{H - B + 16 + 14 * k}" text-anchor="middle" font-size="11" fill="{INK}">{word}</text>')
    parts.append(f'<rect x="{L}" y="{T}" width="{W - L - R}" height="{H - T - B}" fill="none" stroke="{INK}"/>')
    save(name, parts)


def hbars(name, title, xlabel, labels, values):
    """Horizontal bars, the longest first, with the label to the left of each bar."""
    left, row = 330, 30
    height = T + B + row * len(labels)
    top = max(values) * 1.15
    parts = [
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {W} {height}" font-family="sans-serif" font-size="13">',
        f'<rect width="{W}" height="{height}" fill="white"/>',
        f'<text x="{W / 2}" y="18" text-anchor="middle" font-size="15" fill="{INK}">{title}</text>',
        f'<text x="{(left + W - R) / 2}" y="{height - 18}" text-anchor="middle" fill="{INK}">{xlabel}</text>',
    ]
    for i in range(6):
        v = top * i / 5
        x = left + v / top * (W - left - R)
        parts.append(f'<line x1="{x:.1f}" y1="{T}" x2="{x:.1f}" y2="{height - B}" stroke="{GRID}"/>')
        parts.append(f'<text x="{x:.1f}" y="{height - B + 18}" text-anchor="middle" fill="{INK}">{v:.0f}</text>')
    for g, (label, v) in enumerate(zip(labels, values)):
        y = T + g * row + 6
        width = v / top * (W - left - R)
        text = label.split(":")[0]
        parts.append(f'<rect x="{left}" y="{y}" width="{width:.1f}" height="{row - 12}" fill="{BLUE}"/>')
        parts.append(f'<text x="{left - 8}" y="{y + 13}" text-anchor="end" font-size="12" fill="{INK}">{text}</text>')
        parts.append(f'<text x="{left + width + 6:.1f}" y="{y + 13}" font-size="11" fill="{INK}">{v:.1f}</text>')
    parts.append(f'<rect x="{left}" y="{T}" width="{W - left - R}" height="{height - T - B}" fill="none" stroke="{INK}"/>')
    save(name, parts)


def best(rows_, prover, kind):
    """The fastest run per cycle count, leaving out the first proof after a prover start."""
    out = {}
    for r in rows_:
        if r["program"] == "fib" and r["prover"] == prover and r["kind"] == kind and "first proof" not in r["note"] and "one shard" not in r["note"]:
            c, t = float(r["zkvm_cycles"]), float(r["prove_seconds"])
            out[c] = min(t, out.get(c, t))
    return sorted(out.items())


def spaced(points):
    """Labels the points, leaving out a label that would sit on the one before it."""
    out, last = [], 0.0
    for c, t in points:
        near = last and c / last < 2.0
        out.append((c, t, "" if near else f"{t:g} s"))
        last = last if near else c
    return out


def main():
    fib = rows("fib.csv")
    xs = [float(r["x86_instructions"]) for r in fib]
    ys = [float(r["zkvm_cycles"]) for r in fib]
    a, b = fit(xs, ys)
    print(f"cycles = {a:.0f} + {b:.2f} * x86 instructions")
    scatter(
        "cycles-vs-instructions.svg",
        "Fibonacci in Rattle: Ziren cycles against x86 instructions",
        "x86-64 instructions executed (log scale)",
        "Ziren cycles (log scale)",
        [("", BLUE, [(x, y, {"0": "n = 0, 10, 100", "10": "", "100": ""}.get(r["n"], "n = " + r["n"])) for x, y, r in zip(xs, ys, fib)])],
        lines=[(RED, a, b)],
        log=True,
        notes=[f"fit: cycles = {a / 1e6:.2f} M + {b:.1f} × instructions"],
    )

    programs = rows("programs.csv")
    bars(
        "cycles-per-instruction.svg",
        "Ziren cycles per x86 instruction, by program",
        "cycles per x86 instruction",
        [r["program"] for r in programs],
        [float(r["zkvm_cycles"]) / float(r["x86_instructions"]) for r in programs],
    )

    steps = rows("steps.csv")
    last = steps[-1]["emulator"]
    variant = lambda emulator, build: [(float(r["n"]), float(r["zkvm_cycles"]), "") for r in steps if r["emulator"] == emulator and r["build"] == build and int(r["n"]) >= 10]
    scatter(
        "rattle-vs-rust.svg",
        "Fibonacci: Ziren cycles of the Rattle builds on the emulator and of Rust for the zkVM",
        "n (log scale)",
        "Ziren cycles (log scale)",
        [
            ("Rust for the zkVM", "#2e8b57", [(float(r["n"]), float(r["zkvm_cycles"]), "") for r in rows("rust-fib.csv") if int(r["n"]) >= 10]),
            ("Rattle O3, emulator now", BLUE, variant(last, "o3")),
            ("Rattle O3, first emulator", "#e08a00", variant("first version", "o3")),
            ("Rattle baseline, first emulator", RED, variant("first version", "baseline")),
        ],
        log=True,
        connect=True,
        legend=225,
    )

    proofs = rows("proofs.csv")
    cpu, gpu = best(proofs, "cpu", "compressed"), best(proofs, "gpu", "compressed")
    ga, gb = fit([c for c, _ in gpu], [t for _, t in gpu])
    print(f"gpu compressed: {ga:.2f} s + {gb * 1e8:.2f} s per 100M cycles")
    scatter(
        "proving-time-vs-cycles.svg",
        "Compressed proof of the Rattle Fibonacci run: proving time against cycles",
        "Ziren cycles (log scale)",
        "proving time, seconds (log scale)",
        [("24 CPU cores", RED, [(c, t, f"{t:g} s") for c, t in cpu]), ("one GPU", BLUE, spaced(gpu))],
        lines=[(BLUE, ga, gb)],
        log=True,
        notes=[f"one GPU: {ga:.1f} s + {gb * 1e8:.2f} s per 100 M cycles"],
    )
    transformer()


def transformer():
    """The figures of docs/TRANSFORMER.md."""
    runs = rows("transformer.csv")
    last = runs[-2]["emulator"]
    first = runs[0]["emulator"]
    green, orange = "#2e8b57", "#e08a00"

    def total(program, emulator):
        return [(int(r["generated_tokens"]), float(r["zkvm_cycles"])) for r in runs if r["program"] == program and r["emulator"] == emulator]

    def further(points):
        """Cycles of each further token between two measured counts, at the larger count."""
        return [(n, (c - c0) / (n - n0), f"{(c - c0) / (n - n0) / 1e6:.1f} M") for (n0, c0), (n, c) in zip(points, points[1:])]

    plain = lambda points: [(n, c, "") for n, c in points]
    rust, o3, o3_first, dev = total("rust", "-"), total("rattle o3", last), total("rattle o3", first), total("rattle dev", last)
    scatter(
        "transformer-cycles-per-token.svg",
        "Transformer: Ziren cycles of each further generated token",
        "generated tokens after a 5-token prompt (log scale)",
        "Ziren cycles per token (log scale)",
        [
            ("Rattle O3, emulator before", orange, further(o3_first)),
            ("Rattle O3 on the emulator", BLUE, further(o3)),
            ("Rust for the zkVM", green, further(rust)),
        ],
        log=True,
        connect=True,
        legend_at=(120, 118),
    )
    scatter(
        "transformer-rattle-vs-rust.svg",
        "Transformer: Ziren cycles of the whole run",
        "generated tokens after a 5-token prompt (log scale)",
        "Ziren cycles (log scale)",
        [
            ("Rust for the zkVM", green, plain(rust)),
            ("Rattle O3 on the emulator", BLUE, plain(o3)),
            ("Rattle O3, emulator before", orange, plain(o3_first)),
            ("Rattle dev on the emulator", RED, plain(dev)),
        ],
        log=True,
        connect=True,
        legend=215,
    )
    proofs = [r for r in rows("transformer-proofs.csv") if r["prover"] == "1 GPU" and r["run"] != "0"]

    def times(program):
        out = {}
        for r in proofs:
            if r["program"] == program:
                n, t = int(r["generated_tokens"]), float(r["prove_seconds"])
                out[n] = min(t, out.get(n, t))
        return [(n, t, f"{t:g} s") for n, t in sorted(out.items())]

    scatter(
        "transformer-proving-time.svg",
        "Transformer: time of a compressed proof on one GPU",
        "generated tokens after a 5-token prompt (log scale)",
        "proving time, seconds (log scale)",
        [("Rust for the zkVM", green, times("rust")), ("Rattle O3 on the emulator", BLUE, times("rattle o3"))],
        log=True,
        connect=True,
        legend=215,
    )


if __name__ == "__main__":
    main()
