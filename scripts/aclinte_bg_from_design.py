"""Build the home background plate from the approved design reference.

The design reference (docs/mockup-reference-1440x900.png) is the single source of
truth for the home background. This script keeps every pixel of its background and
replaces the pixels the design's own UI covers (logo, tabs, PLAY, dropdowns, mods
panel, character) with the same background continued, so the result can be used as
a full-window background plate behind the app's live UI.

Method: the design's background is a field of near-vertical light streaks, so within
a column it varies by only ~1.4 luma levels over the full height. Each column's
masked spans are therefore filled by linear interpolation in a space where the
gentle vertical brightness trend has been removed, then the trend is added back.
"""
import numpy as np
from PIL import Image

SRC = "/workspace/repo/docs/mockup-reference-1440x900.png"
OUT = "/workspace/repo/packages/oneclient_app/assets/aclinte/bg.png"

# Regions of the design that hold UI (generous boxes, a few px beyond the art).
BOXES = [
    (24, 12, 245, 112),      # logo, wordmark, version line
    (628, 28, 812, 92),      # "Versions" tab and its underline
    (1276, 28, 1392, 82),    # "Mod" label
    (415, 100, 1005, 748),   # PLAY ring, the two dropdowns, the mods panel and its glow
    (1018, 176, 1402, 892),  # character sprite
]


def main():
    a = np.asarray(Image.open(SRC).convert("RGB")).astype(np.float64)
    h, w, _ = a.shape
    assert (w, h) == (1440, 900), (w, h)

    mask = np.zeros((h, w), bool)
    for x0, y0, x1, y1 in BOXES:
        mask[y0:y1, x0:x1] = True

    # vertical brightness trend, measured on clean columns only, then smoothed
    clean_cols = ~mask.any(axis=0)
    row_mean = a[:, clean_cols, :].mean(axis=1)                 # (h, 3)
    k = 101
    pad = k // 2
    padded = np.pad(row_mean, ((pad, pad), (0, 0)), mode="edge")
    kernel = np.ones(k) / k
    trend = np.stack([np.convolve(padded[:, c], kernel, mode="valid") for c in range(3)], axis=1)

    flat = a - trend[:, None, :]                                # background is column-constant here

    out = flat.copy()
    ys = np.arange(h)
    for x in range(w):
        col_mask = mask[:, x]
        if not col_mask.any():
            continue
        clean = ~col_mask
        if not clean.any():
            raise SystemExit(f"column {x} is fully covered")
        cy = ys[clean]
        for c in range(3):
            vals = flat[clean, x, c]
            filled = np.interp(ys[col_mask], cy, vals)
            out[col_mask, x, c] = filled

    plate = np.clip(out + trend[:, None, :], 0, 255)
    img = Image.fromarray(np.round(plate).astype(np.uint8), "RGB")
    img.save(OUT, optimize=True)
    print("wrote", OUT, img.size)

    # how far the plate moved from the design where the design is clean
    diff = np.abs(plate - a)[~mask]
    print("clean-area diff: max", round(float(diff.max()), 3), "mean", round(float(diff.mean()), 4))


if __name__ == "__main__":
    main()
