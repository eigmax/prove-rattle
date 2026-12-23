#!/usr/bin/env python3
"""Writes an input for rattle/contract-dot and the output that the program has to print.

    dot-input.py BYTES SEED INPUT EXPECTED

INPUT gets BYTES pseudo-random bytes (an even number, at most 8192): the first half is one
vector, the second half the other. EXPECTED gets their dot product in decimal and a newline."""

import random
import sys

count, seed = int(sys.argv[1]), int(sys.argv[2])
assert count % 2 == 0 and count <= 8192
generator = random.Random(seed)
data = bytes(generator.randrange(256) for _ in range(count))
half = count // 2
with open(sys.argv[3], "wb") as f:
    f.write(data)
with open(sys.argv[4], "w") as f:
    f.write("%d\n" % sum(a * b for a, b in zip(data[:half], data[half:])))
