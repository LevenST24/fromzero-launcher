"""Makes the icon files the build uses out of the drawings in this folder.

    pip install pillow cairosvg
    python build.py
"""

import io
import struct
from pathlib import Path

import cairosvg
from PIL import Image, ImageFilter

SOURCE = Path(__file__).resolve().parent
ICONS = SOURCE.parent


def drawing(size):
    """The icon at one size, from the version that was made for it."""
    if size <= 24:
        big = cairosvg.svg2png(url=str(SOURCE / f"{size}.svg"), output_width=size * 16, output_height=size * 16)
        return Image.open(io.BytesIO(big)).convert("RGBa").resize((size, size), Image.BOX).convert("RGBA")
    version = "large" if size >= 128 else "medium" if size >= 48 else "small"
    # Shrunk with the colours weighted by their opacity, or the edges turn dark.
    whole = Image.open(SOURCE / f"{version}.png").convert("RGBa")
    icon = whole.resize((size, size), Image.LANCZOS).convert("RGBA")
    red, green, blue, alpha = icon.split()
    alpha = alpha.point(lambda a: 0 if a < 14 else a)  # the faint ring Lanczos leaves
    colours = Image.merge("RGB", (red, green, blue))
    if size < 128:
        colours = colours.filter(ImageFilter.UnsharpMask(0.6, 35, 0))
    return Image.merge("RGBA", (*colours.split(), alpha))


def png(size):
    out = io.BytesIO()
    drawing(size).save(out, "PNG", optimize=True)
    return out.getvalue()


def bitmap(size):
    """An icon entry as Windows has always read it: BGRA from the bottom up, then a mask."""
    icon = drawing(size)
    rows = icon.transpose(Image.FLIP_TOP_BOTTOM)
    header = struct.pack("<IiiHHIIiiII", 40, size, size * 2, 1, 32, 0, size * size * 4, 0, 0, 0, 0)
    mask = bytearray()
    alpha = rows.getchannel("A").load()
    for y in range(size):
        bits = 0
        for x in range(size):
            bits = bits << 1 | (alpha[x, y] == 0)
        width = (size + 31) // 32 * 32
        mask += (bits << (width - size)).to_bytes(width // 8, "big")
    return header + rows.tobytes("raw", "BGRA") + bytes(mask)


def write_ico(path):
    # Tauri gives the window the first entry. The others are the sizes Windows
    # asks for in the tray, on the taskbar and in Start, from 100% to 400%.
    sizes = [32, 16, 20, 24, 30, 36, 40, 48, 60, 64, 72, 80, 96, 128, 256]
    images = [png(size) if size == 256 else bitmap(size) for size in sizes]
    offset = 6 + 16 * len(sizes)
    out = struct.pack("<HHH", 0, 1, len(sizes))
    for size, image in zip(sizes, images):
        out += struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(image), offset)
        offset += len(image)
    path.write_bytes(out + b"".join(images))


def write_icns(path):
    kinds = {b"ic11": 32, b"ic12": 64, b"ic07": 128, b"ic13": 256, b"ic08": 256, b"ic14": 512, b"ic09": 512}
    entries = b"".join(kind + struct.pack(">I", len(data) + 8) + data for kind, data in ((k, png(s)) for k, s in kinds.items()))
    path.write_bytes(b"icns" + struct.pack(">I", len(entries) + 8) + entries)


for name, size in {"32x32": 32, "128x128": 128, "128x128@2x": 256, "icon": 512}.items():
    (ICONS / f"{name}.png").write_bytes(png(size))
(ICONS / "tray").mkdir(exist_ok=True)
for size in (16, 20, 24, 32, 40, 48, 64):
    (ICONS / "tray" / f"{size}.png").write_bytes(png(size))
write_ico(ICONS / "icon.ico")
write_icns(ICONS / "icon.icns")
