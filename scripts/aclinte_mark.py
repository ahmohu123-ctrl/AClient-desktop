"""The AClinte mark: the rotating square inside the circle, from the 0.1.0 build.

The 0.1.0 build drew this as an inline SVG (AClient/ui/index.html, `#mark`): a
square, a diamond and a circle, each stroked three times (5.2 at 0.10, 2.6 at
0.16, 1.7 at full) in the launcher's lime, round joins and caps. That is the
logo the intro spins, and it is the one mark every screen should use.

This renders it once, at 4x, then downsamples, so no size is redrawn by hand.
"""
import numpy as np
from PIL import Image, ImageDraw

LIME = (201, 242, 75)
SS = 4                      # supersample factor
STROKES = [(5.2, 0.10), (2.6, 0.16), (1.7, 1.0)]
SQUARE_HALF = 71.56
DIAMOND_HALF = 101.20
CIRCLE_R = 33.0
ART = DIAMOND_HALF + 2.6    # the artwork's own extent, stroke included
MARGIN = 0.04               # 4% breathing room around it


def render(size: int) -> Image.Image:
    canvas_px = size * SS
    scale = canvas_px * (1.0 - 2 * MARGIN) / (2 * ART)
    c = canvas_px / 2.0
    img = Image.new("RGBA", (canvas_px, canvas_px), (0, 0, 0, 0))

    for width_units, opacity in STROKES:
        layer = Image.new("RGBA", (canvas_px, canvas_px), (0, 0, 0, 0))
        draw = ImageDraw.Draw(layer)
        w = max(1, round(width_units * scale))
        colour = LIME + (round(255 * opacity),)

        square = [
            (c - SQUARE_HALF * scale, c - SQUARE_HALF * scale),
            (c + SQUARE_HALF * scale, c - SQUARE_HALF * scale),
            (c + SQUARE_HALF * scale, c + SQUARE_HALF * scale),
            (c - SQUARE_HALF * scale, c + SQUARE_HALF * scale),
            (c - SQUARE_HALF * scale, c - SQUARE_HALF * scale),
        ]
        draw.line(square, fill=colour, width=w, joint="curve")

        diamond = [
            (c + DIAMOND_HALF * scale, c),
            (c, c + DIAMOND_HALF * scale),
            (c - DIAMOND_HALF * scale, c),
            (c, c - DIAMOND_HALF * scale),
            (c + DIAMOND_HALF * scale, c),
        ]
        draw.line(diamond, fill=colour, width=w, joint="curve")

        r = CIRCLE_R * scale
        draw.ellipse([c - r, c - r, c + r, c + r], outline=colour, width=w)

        img = Image.alpha_composite(img, layer)

    return img.resize((size, size), Image.LANCZOS)


def main():
    root = "/workspace/repo/packages/oneclient_app"
    out = f"{root}/assets/aclinte/mark-512.png"
    for size in (512, 256, 128, 64, 32, 16):
        img = render(size)
        path = out if size == 512 else out.replace("512", str(size))
        img.save(path, optimize=True)
        print("wrote", path, img.size)

    # the header and the intro draw this one
    render(512).save(f"{root}/assets/aclinte/logo.png", optimize=True)
    print("wrote", f"{root}/assets/aclinte/logo.png")

    # the app icon set, and the exe/installer icon that build.rs and the bundle read
    for name, size in (("32x32", 32), ("64x64", 64), ("128x128", 128), ("128x128@2x", 256),
                       ("256x256", 256), ("512x512", 512)):
        render(size).save(f"{root}/icons/{name}.png", optimize=True)
        print("wrote", f"{root}/icons/{name}.png")

    ico = render(256)
    ico.save(f"{root}/icons/icon.ico",
             sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)])
    print("wrote", f"{root}/icons/icon.ico")


if __name__ == "__main__":
    main()
