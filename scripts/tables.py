#!/usr/bin/env python3
"""Prints the tables of the README and the walkthrough, as Markdown, from the measurements in data/."""

import csv
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from plot import best, fit, rows


def table(header, lines):
    print("| " + " | ".join(header) + " |")
    print("|" + "---|" * len(header))
    for line in lines:
        print("| " + " | ".join(str(cell) for cell in line) + " |")
    print()


def seconds(value):
    return "" if value is None else f"{value:g} s"


def main():
    fib = rows("fib.csv")
    proofs = rows("proofs.csv")
    by_cycles = lambda prover, kind: dict(best(proofs, prover, kind))

    print("### execution\n")
    table(
        ["n", "x86 instructions", "Ziren cycles", "cycles per x86 instruction", "executor time"],
        [
            (f'{int(r["n"]):,}', f'{int(r["x86_instructions"]):,}', f'{int(r["zkvm_cycles"]):,}',
             f'{int(r["zkvm_cycles"]) / int(r["x86_instructions"]):.1f}', r["executor_seconds"] + " s")
            for r in fib
        ],
    )
    a, b = fit([float(r["x86_instructions"]) for r in fib], [float(r["zkvm_cycles"]) for r in fib])
    print(f"fit: cycles = {a:,.0f} + {b:.1f} x instructions\n")

    print("### cost reductions\n")
    steps = rows("steps.csv")
    emulators = list(dict.fromkeys(r["emulator"] for r in steps))
    at = {(r["emulator"], r["build"], int(r["n"])): (int(r["x86_instructions"]), int(r["zkvm_cycles"])) for r in steps}
    lines = []
    for emulator in emulators:
        line = [emulator]
        for build in ("baseline", "dev", "o3"):
            (i0, c0), (i1, c1) = at[emulator, build, 0], at[emulator, build, 100000]
            line += [f"{c1 / 1e6:.1f} M", f"{(c1 - c0) / (i1 - i0):.1f}"]
        lines.append(line)
    table(["emulator", "baseline build", "per x86 instruction", "dev build", "per x86 instruction", "O3 build", "per x86 instruction"], lines)

    print("### builds\n")
    table(
        ["build", "x86 instructions, n = 0", "per iteration", "n = 100,000"],
        [(build, f"{at['first version', build, 0][0]:,}", f"{(at['first version', build, 100000][0] - at['first version', build, 0][0]) / 100000:.1f}", f"{at['first version', build, 100000][0]:,}") for build in ("baseline", "dev", "o3")],
    )

    print("### Rattle on the emulator and Rust for the zkVM\n")
    rust = {int(r["n"]): int(r["zkvm_cycles"]) for r in rows("rust-fib.csv")}
    last = emulators[-1]
    lines = []
    for n in sorted(rust):
        first_baseline, first_o3, now_o3 = at["first version", "baseline", n][1], at["first version", "o3", n][1], at[last, "o3", n][1]
        lines.append((f"{n:,}", f"{first_baseline:,}", f"{first_o3:,}", f"{now_o3:,}", f"{rust[n]:,}", f"{first_baseline / rust[n]:,.0f}", f"{now_o3 / rust[n]:,.1f}"))
    table(["n", "Rattle baseline, first emulator", "Rattle O3, first emulator", "Rattle O3, emulator now", "Rust", "baseline / Rust", "O3 now / Rust"], lines)
    loop = lambda cycles: (cycles[1000000] - cycles[100000]) / 900000
    o3 = {n: at[last, "o3", n] for n in (100000, 1000000)}
    per_iteration = (o3[1000000][0] - o3[100000][0]) / 900000
    per_instruction = (o3[1000000][1] - o3[100000][1]) / (o3[1000000][0] - o3[100000][0])
    print(f"per iteration: Rattle O3 {per_iteration:.2f} x86 instructions x {per_instruction:.1f} cycles = {per_iteration * per_instruction:.1f} cycles; Rust {loop(rust):.1f} cycles\n")

    print("### programs\n")
    table(
        ["program", "built by", "x86 instructions", "Ziren cycles", "cycles per x86 instruction"],
        [
            (r["program"], r["built_by"], f'{int(r["x86_instructions"]):,}', f'{int(r["zkvm_cycles"]):,}',
             f'{int(r["zkvm_cycles"]) / int(r["x86_instructions"]):.1f}')
            for r in rows("programs.csv")
        ],
    )

    print("### proving\n")
    cpu_core, cpu_comp = by_cycles("cpu", "core"), by_cycles("cpu", "compressed")
    gpu_core, gpu_comp = by_cycles("gpu", "core"), by_cycles("gpu", "compressed")
    size = {(r["prover"], r["kind"], r["zkvm_cycles"]): r["proof_bytes"] for r in proofs if r["program"] == "fib"}
    lines = []
    for r in fib:
        c = float(r["zkvm_cycles"])
        core_size = size.get(("gpu", "core", r["zkvm_cycles"]))
        lines.append((
            f'{int(r["n"]):,}', f'{c / 1e6:,.1f} M',
            seconds(cpu_core.get(c)), seconds(cpu_comp.get(c)), seconds(gpu_core.get(c)), seconds(gpu_comp.get(c)),
            "" if not core_size else f"{int(core_size) / 1e6:.1f} MB",
            "" if c not in gpu_comp else f'{int(size[("gpu", "compressed", r["zkvm_cycles"])]) / 1e3:.1f} kB',
        ))
    table(["n", "cycles", "CPU core", "CPU compressed", "GPU core", "GPU compressed", "core proof (GPU)", "compressed proof"], lines)
    ga, gb = fit(list(gpu_comp), list(gpu_comp.values()))
    print(f"fit, one GPU, compressed: {ga:.1f} s + {gb * 1e8:.2f} s per 100 M cycles\n")

    print("### every run\n")
    table(
        ["program", "n", "prover", "kind", "run", "proving time", "verify time", "proof bytes", "note"],
        [(r["program"], r["n"], r["prover"], r["kind"], r["run"], r["prove_seconds"] + " s", r["verify_seconds"] and r["verify_seconds"] + " s",
          r["proof_bytes"] and f'{int(r["proof_bytes"]):,}', r["note"]) for r in proofs],
    )


if __name__ == "__main__":
    main()
