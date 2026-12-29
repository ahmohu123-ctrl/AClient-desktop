"""Build the home background plate and the character cut-out from the approved design.

The approved design (docs/aclinte-home-design.png) is the single source of truth for
both. This script keeps every background pixel of it and replaces the pixels its own
UI covers with the same background continued, so the plate can sit behind the app's
live UI; the character is then cut out of the design against that plate.

The design's background is a field of soft near-vertical streaks, so within a column
it varies by only a couple of luma levels over the full height. Each column's masked
spans are filled by linear interpolation in a space where the gentle vertical
brightness trend has been removed, then the trend is added back.
"""
import numpy as np
from PIL import Image, ImageFilter

SRC = "/workspace/repo/docs/aclinte-home-design.png"
BG_OUT = "/workspace/repo/packages/oneclient_app/assets/aclinte/bg.png"
CHAR_OUT = "/workspace/repo/packages/oneclient_app/assets/aclinte/char.png"
MARK_OUT = "/workspace/repo/packages/oneclient_app/assets/aclinte/logo.png"
# the target mark, at the rect the app draws it in (84x84 centred on 80,66)
MARK_BOX = (38, 24, 122, 108)

# Regions of the design that hold UI (generous boxes, a few px beyond the art).
UI_BOXES = [
    (24, 8, 236, 126),         # target mark, wordmark, version line
    (264, 24, 966, 100),       # Versions / Create New Profile / Mod Library
    (1150, 0, 1440, 52),       # window buttons
    (330, 195, 1160, 845),     # PLAY ring, profile row, mods panel, login row
]
# the character, cut out of the design against the plate
CHAR_BOX = (1138, 182, 1348, 862)


def trend_of(a, mask):
    h = a.shape[0]
    clean_cols = ~mask.any(axis=0)
    row_mean = a[:, clean_cols, :].mean(axis=1)
    k = 101
    pad = k // 2
    padded = np.pad(row_mean, ((pad, pad), (0, 0)), mode="edge")
    kernel = np.ones(k) / k
    return np.stack([np.convolve(padded[:, c], kernel, mode="valid") for c in range(3)], axis=1)


def fill_columns(a, mask, trend):
    """Start every covered pixel at its column's median background, then let it diffuse.

    A straight vertical interpolation smears whatever brightness the box's top and bottom
    edges happen to have right through the middle, which showed up as a bright band where
    the character stands. Diffusion pulls from all four sides instead, so the streaks keep
    their own level and only the covered pixels change.
    """
    h, w = mask.shape
    flat = a - trend[:, None, :]
    out = flat.copy()
    ys = np.arange(h)
    for x in range(w):
        col = mask[:, x]
        if not col.any():
            continue
        clean = ~col
        if not clean.any():
            raise SystemExit(f"column {x} is fully covered")
        for c in range(3):
            out[col, x, c] = np.median(flat[clean, x, c])

    for _ in range(600):
        padded = np.pad(out, ((1, 1), (1, 1), (0, 0)), mode="edge")
        avg = (padded[:-2, 1:-1] + padded[2:, 1:-1] + padded[1:-1, :-2] + padded[1:-1, 2:]) * 0.25
        out[mask] = avg[mask]

    return np.clip(out + trend[:, None, :], 0, 255)


def largest_component(mask):
    from collections import deque
    h, w = mask.shape
    seen = np.zeros((h, w), bool)
    best = None
    best_n = 0
    for sy in range(h):
        for sx in range(w):
            if not mask[sy, sx] or seen[sy, sx]:
                continue
            q = deque([(sy, sx)])
            seen[sy, sx] = True
            comp = []
            while q:
                y, x = q.popleft()
                comp.append((y, x))
                for dy, dx in ((1, 0), (-1, 0), (0, 1), (0, -1)):
                    ny, nx = y + dy, x + dx
                    if 0 <= ny < h and 0 <= nx < w and mask[ny, nx] and not seen[ny, nx]:
                        seen[ny, nx] = True
                        q.append((ny, nx))
            if len(comp) > best_n:
                best_n = len(comp)
                best = comp
    out = np.zeros((h, w), bool)
    for y, x in best or []:
        out[y, x] = True
    return out


def fill_holes(solid):
    from collections import deque
    h, w = solid.shape
    outside = np.zeros((h, w), bool)
    q = deque()
    for y in range(h):
        for x in (0, w - 1):
            if not solid[y, x] and not outside[y, x]:
                outside[y, x] = True
                q.append((y, x))
    for x in range(w):
        for y in (0, h - 1):
            if not solid[y, x] and not outside[y, x]:
                outside[y, x] = True
                q.append((y, x))
    while q:
        y, x = q.popleft()
        for dy, dx in ((1, 0), (-1, 0), (0, 1), (0, -1)):
            ny, nx = y + dy, x + dx
            if 0 <= ny < h and 0 <= nx < w and not solid[ny, nx] and not outside[ny, nx]:
                outside[ny, nx] = True
                q.append((ny, nx))
    return ~outside


def main():
    a = np.asarray(Image.open(SRC).convert("RGB")).astype(np.float64)
    h, w, _ = a.shape
    print("design", w, h)

    mask = np.zeros((h, w), bool)
    for x0, y0, x1, y1 in UI_BOXES:
        mask[y0:y1, x0:x1] = True
    cx0, cy0, cx1, cy1 = CHAR_BOX
    mask[cy0:cy1, cx0:cx1] = True

    trend = trend_of(a, mask)
    plate = fill_columns(a, mask, trend)
    Image.fromarray(np.round(plate).astype(np.uint8), "RGB").save(BG_OUT, optimize=True)
    print("wrote", BG_OUT)

    # the character: its own pixels. Around the figure the background never goes above
    # about 15 luma, so the figure is everything brighter than that; the dark lines inside
    # it are holes and get filled back in.
    region = a[cy0:cy1, cx0:cx1]
    lum = region.mean(axis=2)
    solid = lum > 20.0
    solid = largest_component(solid)
    solid = fill_holes(solid)
    ramp = np.clip((lum - 16.0) / 6.0, 0.0, 1.0)
    alpha = np.where(solid, np.maximum(ramp, 0.85), 0.0)
    alpha_img = Image.fromarray((alpha * 255).astype(np.uint8), "L").filter(ImageFilter.GaussianBlur(0.6))
    rgba = np.dstack([region.astype(np.uint8), np.asarray(alpha_img)])
    Image.fromarray(rgba, "RGBA").save(CHAR_OUT, optimize=True)
    ys, xs = np.where(np.asarray(alpha_img) > 40)
    print("wrote", CHAR_OUT, "opaque bbox:",
          (int(xs.min()) + cx0, int(ys.min()) + cy0, int(xs.max()) + cx0, int(ys.max()) + cy0))
    print("CHAR_LEFT", cx0, "CHAR_TOP", cy0, "CHAR_W", cx1 - cx0, "CHAR_H", cy1 - cy0)

    # the mark: the design's own strokes, alpha from how bright they are against the
    # dark plate, so nothing about it is redrawn
    mx0, my0, mx1, my1 = MARK_BOX
    mark = a[my0:my1, mx0:mx1]
    mark_lum = mark.mean(axis=2)
    mark_alpha = np.clip((mark_lum - 14.0) / 26.0, 0.0, 1.0)
    mark_rgba = np.dstack([mark.astype(np.uint8), (mark_alpha * 255).astype(np.uint8)])
    Image.fromarray(mark_rgba, "RGBA").save(MARK_OUT, optimize=True)
    print("wrote", MARK_OUT, "lime px", int((mark_alpha > 0.5).sum()))

    clean = ~mask
    print("clean-area diff:", float(np.abs(plate - a)[clean].max()))


if __name__ == "__main__":
    main()
