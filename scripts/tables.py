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
    names = list(dict.fromkeys(r["step"] for r in steps))
    lines = []
    for name in names:
        at = {int(r["n"]): (int(r["x86_instructions"]), int(r["zkvm_cycles"])) for r in steps if r["step"] == name}
        (i0, c0), (i1, c1) = at[0], at[100000]
        lines.append((name, f"{i0:,}", f"{(i1 - i0) / 100000:.1f}", f"{i1:,}", f"{c1:,}", f"{(c1 - c0) / (i1 - i0):.1f}", f"{c0 / 1e6:.2f} M"))
    table(["step", "x86 instructions, n = 0", "x86 instructions per iteration", "x86 instructions, n = 100,000", "Ziren cycles, n = 100,000", "cycles per x86 instruction in the loop", "cycles, n = 0"], lines)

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
