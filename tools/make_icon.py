"""Draws Arklight's icon: a glowing arch (the "ark") with a spark of light at its tip.
Run: python tools/make_icon.py  -> assets/arklight.ico (16-256 px) and assets/arklight.png (preview)."""
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw, ImageFilter

S = 1024  # drawn large, then shrunk for crisp small sizes
OUT = Path(__file__).resolve().parent.parent / "assets"


def lerp(a, b, t):
    return tuple(round(x + (y - x) * t) for x, y in zip(a, b))


def vertical_gradient(size, top, bottom):
    g = Image.new("RGBA", size)
    d = ImageDraw.Draw(g)
    for y in range(size[1]):
        d.line([(0, y), (size[0], y)], fill=lerp(top, bottom, y / (size[1] - 1)) + (255,))
    return g


def diagonal_gradient(size, a, b):
    small = Image.new("RGBA", (2, 2))
    small.putdata([a + (255,), lerp(a, b, 0.5) + (255,), lerp(a, b, 0.5) + (255,), b + (255,)])
    return small.resize(size, Image.BILINEAR)


def icon():
    # Tile: rounded square, dark like Arklight's window.
    tile_mask = Image.new("L", (S, S), 0)
    ImageDraw.Draw(tile_mask).rounded_rectangle([40, 40, S - 40, S - 40], radius=220, fill=255)
    img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    img.paste(vertical_gradient((S, S), (34, 38, 62), (13, 14, 22)), (0, 0), tile_mask)
    rim = Image.new("L", (S, S), 0)
    ImageDraw.Draw(rim).rounded_rectangle([40, 40, S - 40, S - 40], radius=220, outline=255, width=6)
    img.paste((255, 255, 255, 30), (0, 0), rim)

    # The arch: an "A" without its bar, thick strokes with round joins.
    apex, left, right = (512, 300), (262, 790), (762, 790)
    arch = Image.new("L", (S, S), 0)
    d = ImageDraw.Draw(arch)
    d.line([left, apex, right], fill=255, width=118, joint="curve")
    for x, y in (left, right, apex):
        d.ellipse([x - 59, y - 59, x + 59, y + 59], fill=255)
    arch = ImageChops.multiply(arch, tile_mask)
    color = diagonal_gradient((S, S), (150, 168, 255), (110, 131, 248))

    glow = arch.filter(ImageFilter.GaussianBlur(46))
    img.paste((110, 131, 248, 255), (0, 0), glow.point(lambda v: v * 0.55))
    img.paste(color, (0, 0), arch)

    # The light: a four-point spark above the apex, with a soft halo.
    cx, cy = 512, 196
    spark = Image.new("L", (S, S), 0)
    sd = ImageDraw.Draw(spark)
    long, short = 118, 24
    sd.polygon([(cx, cy - long), (cx + short, cy - short), (cx + long, cy), (cx + short, cy + short),
                (cx, cy + long), (cx - short, cy + short), (cx - long, cy), (cx - short, cy - short)], fill=255)
    halo = Image.new("L", (S, S), 0)
    ImageDraw.Draw(halo).ellipse([cx - 90, cy - 90, cx + 90, cy + 90], fill=255)
    img.paste((190, 200, 255, 255), (0, 0), ImageChops.multiply(halo.filter(ImageFilter.GaussianBlur(50)), tile_mask))
    img.paste((255, 255, 255, 255), (0, 0), spark)
    return img


if __name__ == "__main__":
    OUT.mkdir(exist_ok=True)
    big = icon()
    big.resize((512, 512), Image.LANCZOS).save(OUT / "arklight.png")
    big.save(OUT / "arklight.ico", sizes=[(s, s) for s in (16, 20, 24, 32, 40, 48, 64, 128, 256)])
    print("wrote", OUT / "arklight.ico")
