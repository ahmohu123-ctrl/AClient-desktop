"""Turn a raw BGRA frame file from the fixed-step take into numbered PNGs."""
import os
import sys

from PIL import Image

raw, w, h, n, out = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), int(sys.argv[4]), sys.argv[5]
os.makedirs(out, exist_ok=True)
made = 0
with open(raw, "rb") as f:
    for i in range(n):
        b = f.read(w * h * 4)
        if len(b) < w * h * 4:
            break
        Image.frombytes("RGB", (w, h), b, "raw", "BGRA").save(os.path.join(out, "f%04d.png" % i))
        made += 1
print("png frames written:", made)
