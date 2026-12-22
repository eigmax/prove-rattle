#!/usr/bin/env python3
"""Prints the cost tables of the emulator from data/profile-guest.csv and data/profile-x86.csv, as
Markdown, and draws docs/figures/emulator-cost.svg. The two files are the output of
`profile` (host/src/bin/profile.rs) and of the `x86profile` example of the emulator."""

import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from plot import hbars, rows

# The innermost function at an address decides the part; the first pattern that matches wins.
PARTS = [
    ("instruction loop: counters, look-up of the decoded form, dispatch", r"^(run_observed|index<|add<x86emu::D>|non_null<.*x86emu::D>|copy_nonoverlapping|branch<|from_residual|as_ptr|chain_|block|advance)"),
    ("guest memory: address check and access", r"^(ptr|ptr_slow|read|write|push|pop|locate|bytes|host|load8|load4|store8|store4|read_unaligned|write_unaligned)"),
    ("operands of a decoded form", r"^(exec|dget|dset|rm_get|rm_set)"),
    ("register access by operand width", r"^(getr|setr|reg|set_reg)"),
    ("effective address", r"^ea$"),
    ("64-bit address arithmetic", r"^(wrapping_add|wrapping_sub)"),
    ("arithmetic and logic", r"^(alu|shift|mask|sx|muldiv|overflowing_mul|wrapping_mul)"),
    ("flags and conditions", r"^(flags_|szp|neg|cond|materialize|count_ones)"),
    ("decoding, at the first visit of an address", r"^(predecode|rd32|push_mut|grow|reserve)"),
    ("general decoder (rare forms) and system calls", r"^(step|two_byte|vex|syscall|sys_|iov|map|refill_code|modrm)"),
]
REST = "loading, hashing and commit: the executable, SHA-256, the start and end of the guest"


def part(function):
    for name, pattern in PARTS:
        if re.search(pattern, function):
            return name
    return REST


def table(header, lines):
    print("| " + " | ".join(header) + " |")
    print("|" + "---|" * len(header))
    for line in lines:
        print("| " + " | ".join(str(cell) for cell in line) + " |")
    print()


def main():
    guest = rows("profile-guest.csv")
    x86 = rows("profile-x86.csv")
    runs = sorted({r["run"] for r in guest}, key=lambda s: int(s[1:]))
    instructions = {run: sum(int(r["x86_instructions"]) for r in x86 if r["run"] == run and r["kind"] == "form") for run in runs}
    cycles = {run: {} for run in runs}
    for r in guest:
        name = part(r["function"])
        cycles[r["run"]][name] = cycles[r["run"]].get(name, 0) + int(r["cycles"])
    names = [name for name, _ in PARTS] + [REST]
    small, large = runs[0], runs[-1]
    loop_cycles = {name: cycles[large].get(name, 0) - cycles[small].get(name, 0) for name in names}
    loop_instructions = instructions[large] - instructions[small]
    total = sum(loop_cycles.values())

    print(f"### where the cycles go (Fibonacci, {large} minus {small}: {loop_instructions:,} x86 instructions, {total:,} cycles)\n")
    order = sorted(names, key=lambda name: -loop_cycles[name])
    table(
        ["part of the emulator", "cycles per x86 instruction", "share"],
        [(name, f"{loop_cycles[name] / loop_instructions:.1f}", f"{100 * loop_cycles[name] / total:.1f}%") for name in order if loop_cycles[name] > 0]
        + [("total", f"{total / loop_instructions:.1f}", "100%")],
    )
    hbars(
        "emulator-cost.svg",
        "Ziren cycles per x86 instruction, by part of the emulator",
        "cycles per x86 instruction",
        [name for name in order if loop_cycles[name] / loop_instructions >= 0.05],
        [loop_cycles[name] / loop_instructions for name in order if loop_cycles[name] / loop_instructions >= 0.05],
    )

    print(f"### fixed cost ({small}: {instructions[small]:,} x86 instructions, {sum(cycles[small].values()):,} cycles)\n")
    table(
        ["part", "cycles", "share"],
        [(name, f"{cycles[small].get(name, 0):,}", f"{100 * cycles[small].get(name, 0) / sum(cycles[small].values()):.1f}%")
         for name in sorted(names, key=lambda name: -cycles[small].get(name, 0)) if cycles[small].get(name, 0) > 0],
    )

    for run in runs:
        forms = sorted(((int(r["x86_instructions"]), r["name"]) for r in x86 if r["run"] == run and r["kind"] == "form"), reverse=True)
        print(f"### x86 instructions by form ({run}: {instructions[run]:,})\n")
        table(["form", "instructions", "share"], [(name, f"{count:,}", f"{100 * count / instructions[run]:.1f}%") for count, name in forms[:12]])
        functions = sorted(((int(r["x86_instructions"]), r["name"]) for r in x86 if r["run"] == run and r["kind"] == "function"), reverse=True)
        grouped = {}
        for count, name in functions:
            key = "`_table_*` (start-up tables of the runtime)" if name.startswith("_table_") else f"`{name}`"
            grouped[key] = grouped.get(key, 0) + count
        print(f"### x86 instructions by function ({run})\n")
        table(["function", "instructions", "share"],
              [(name, f"{count:,}", f"{100 * count / instructions[run]:.1f}%") for name, count in sorted(grouped.items(), key=lambda kv: -kv[1])[:8]])


if __name__ == "__main__":
    main()
