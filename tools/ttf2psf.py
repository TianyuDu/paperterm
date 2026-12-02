#!/usr/bin/env python3
"""Turn a monospace TrueType font into a 1-bit PSF2 font for PaperTerm.

    ttf2psf.py FONT.ttf FALLBACK.psfu WIDTHxHEIGHT OUT.psfu

The e-ink panel is drawn in pure black and white, so glyphs are rasterized
with FreeType's monochrome hinting rather than smoothed. The em size is
HEIGHT / LINE_HEIGHT, which for a font whose advance is 0.6 em (JetBrains
Mono) makes a WIDTH x HEIGHT cell with HEIGHT = 2 * WIDTH fit exactly.

Box drawing, block elements and whatever the TrueType font lacks come from
FALLBACK, a PSF2 font (Spleen) stretched to the cell: its line art is drawn
to tile a cell edge to edge, which an outline font's is not at our line height.

Needs Pillow (built with FreeType) and fontTools.
"""
import struct
import sys
from fractions import Fraction

from fontTools.ttLib import TTFont
from PIL import Image, ImageDraw, ImageFont

LINE_HEIGHT = 1.2  # cell height in ems
BASELINE = 0.79  # baseline, as a fraction of the cell height from its top
PSF2_MAGIC = b"\x72\xb5\x4a\x86"


def read_psf(path):
    """{char: rows of 0/1}, width, height."""
    data = open(path, "rb").read()
    assert data[:4] == PSF2_MAGIC, "not a PSF2 font"
    _, headersize, flags, length, charsize, height, width = struct.unpack("<7I", data[4:32])
    assert flags & 1, "no unicode table"
    bpr = (width + 7) // 8
    glyphs, index = {}, 0
    for entry in data[headersize + length * charsize :].split(b"\xff")[:length]:
        start = headersize + index * charsize
        bitmap = data[start : start + charsize]
        rows = [[bitmap[y * bpr + x // 8] >> (7 - x % 8) & 1 for x in range(width)] for y in range(height)]
        for char in entry.split(b"\xfe")[0].decode("utf-8", "replace"):
            glyphs.setdefault(char, rows)
        index += 1
    return glyphs, width, height


def stretch(ink, scale):
    """The source pixel to draw at each scaled pixel along one axis.

    Every `den` pixels become `num`: each is repeated num // den times and
    the repeats left over go to the ones with the least ink, the gaps between
    strokes, so that every stroke keeps the same thickness.
    """
    num, den = scale.numerator, scale.denominator
    out = []
    for start in range(0, len(ink), den):
        group = range(start, min(start + den, len(ink)))
        lightest = sorted(group, key=lambda i: ink[i])[: num % den]
        for i in group:
            out += [i] * (num // den + (i in lightest))
    return out


def main(ttf_path, fallback_path, size, out_path):
    width, height = map(int, size.split("x"))
    fallback, fw, fh = read_psf(fallback_path)
    scale = Fraction(height, fh)
    assert fw * scale == width, "fallback font has a different aspect ratio"
    col_ink = [sum(rows[y][x] for rows in fallback.values() for y in range(fh)) for x in range(fw)]
    row_ink = [sum(sum(rows[y]) for rows in fallback.values()) for y in range(fh)]
    cols, rows_map = stretch(col_ink, scale), stretch(row_ink, scale)

    em = height / LINE_HEIGHT
    font = ImageFont.truetype(ttf_path, em, layout_engine=ImageFont.Layout.BASIC)
    in_ttf = {chr(cp) for cp in TTFont(ttf_path, lazy=True).getBestCmap() if 0x20 <= cp < 0x7F or 0xA0 <= cp < 0x10000}
    x0 = round((width - font.getlength("M")) / 2)
    baseline = round(height * BASELINE)

    def from_ttf(char):
        image = Image.new("1", (width, height), 0)
        draw = ImageDraw.Draw(image)
        draw.fontmode = "1"
        draw.text((x0, baseline), char, font=font, fill=1, anchor="ls")
        px = image.load()
        return [[px[x, y] for x in range(width)] for y in range(height)]

    def from_fallback(char):
        return [[fallback[char][y][x] for x in cols] for y in rows_map]

    def tiles(char):  # line art that must meet its neighbours at the cell's edges
        return 0x2500 <= ord(char) < 0x25A0 or 0x2800 <= ord(char) < 0x2900

    bitmaps, table = b"", b""
    chars = sorted(in_ttf | set(fallback))
    for char in chars:
        use_ttf = char in in_ttf and not (tiles(char) and char in fallback)
        rows = from_ttf(char) if use_ttf else from_fallback(char)
        for row in rows:
            row = row + [0] * (-width % 8)
            bitmaps += bytes(sum(bit << (7 - i) for i, bit in enumerate(row[b : b + 8])) for b in range(0, len(row), 8))
        table += char.encode("utf-8") + b"\xff"
    charsize = (width + 7) // 8 * height
    header = PSF2_MAGIC + struct.pack("<7I", 0, 32, 1, len(chars), charsize, height, width)
    open(out_path, "wb").write(header + bitmaps + table)
    print(f"{out_path}: {len(chars)} glyphs, {width}x{height}, em {em:.2f}, baseline {baseline}")


if __name__ == "__main__":
    if len(sys.argv) != 5:
        sys.exit(__doc__)
    main(*sys.argv[1:])
