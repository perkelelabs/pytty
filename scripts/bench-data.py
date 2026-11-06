"""Writes the throughput benchmark's input (docs/performance.md): 100 MB of shell-like lines
with 256-colour and truecolour SGR, deterministic (seed 42), byte for byte the file
apps/macos/scripts/bench.sh generates.

    python3 -I scripts/bench-data.py OUT
"""
import random
import sys

random.seed(42)
words = "lorem ipsum dolor sit amet consectetur adipiscing elit sed do eiusmod tempor".split()
target, size = 100 * 1024 * 1024, 0
with open(sys.argv[1], "w") as f:
    while size < target:
        parts = []
        for _ in range(random.randint(4, 14)):
            w = random.choice(words)
            r = random.random()
            if r < 0.3:
                w = f"\x1b[38;5;{random.randint(0, 255)}m{w}\x1b[0m"
            elif r < 0.45:
                w = f"\x1b[1;38;2;{random.randint(0,255)};{random.randint(0,255)};{random.randint(0,255)}m{w}\x1b[0m"
            parts.append(w)
        line = " ".join(parts) + "\n"
        f.write(line)
        size += len(line.encode())
