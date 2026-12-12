#!/usr/bin/env python3
"""Turn a screen saved by the tests into a PNG.

    PAPERTERM_TEST_DUMP=/tmp/screens cargo test
    tools/dump2png.py /tmp/screens/readme-landscape-2160x1620.rgb565 docs/landscape.png --frame

The tests save each screen as raw RGB565 in a file whose name ends in
-WIDTHxHEIGHT.rgb565. --frame puts a plain tablet-like border around it.
Needs nothing but Python's standard library.
"""

import re
import struct
import sys
import zlib

BEZEL, RADIUS, EDGE = 56, 72, 3
BEZEL_GREY, EDGE_GREY, SCREEN_EDGE_GREY = 0xD6, 0x8C, 0x5A


def grey_rows(path):
    """The dump as rows of 8-bit grey."""
    match = re.search(r"-(\d+)x(\d+)\.rgb565$", path)
    if not match:
        sys.exit(f"{path}: the name does not end in -WIDTHxHEIGHT.rgb565")
    width, height = int(match[1]), int(match[2])
    raw = open(path, "rb").read()
    if len(raw) != width * height * 2:
        sys.exit(f"{path}: {len(raw)} bytes, expected {width * height * 2}")
    # Little-endian RGB565: the high byte holds red and most of green, which
    # is all the grey a black-and-white screen needs.
    high = raw[1::2].translate(bytes(round((b >> 3) * 255 / 31) for b in range(256)))
    return width, height, [high[y * width:(y + 1) * width] for y in range(height)]


def framed(width, height, rows):
    """Rows of grey and of alpha with a rounded border around the screen."""
    full_w, full_h = width + 2 * BEZEL, height + 2 * BEZEL
    grey = [bytearray([BEZEL_GREY]) * full_w for _ in range(full_h)]
    alpha = [bytearray([255]) * full_w for _ in range(full_h)]
    for y in range(full_h):
        if y < EDGE or y >= full_h - EDGE:
            grey[y][:] = bytes([EDGE_GREY]) * full_w
        grey[y][:EDGE] = grey[y][full_w - EDGE:] = bytes([EDGE_GREY]) * EDGE
    # A thin dark line around the screen, then the screen itself.
    line = 2
    for y in range(BEZEL - line, BEZEL + height + line):
        grey[y][BEZEL - line:BEZEL + width + line] = bytes([SCREEN_EDGE_GREY]) * (width + 2 * line)
    for y, row in enumerate(rows):
        grey[y + BEZEL][BEZEL:BEZEL + width] = row
    # Round the outer corners.
    for cy in range(RADIUS):
        for cx in range(RADIUS):
            distance = ((RADIUS - cx - 0.5) ** 2 + (RADIUS - cy - 0.5) ** 2) ** 0.5
            if distance <= RADIUS - EDGE:
                continue
            for x, y in ((cx, cy), (full_w - 1 - cx, cy), (cx, full_h - 1 - cy), (full_w - 1 - cx, full_h - 1 - cy)):
                if distance > RADIUS:
                    alpha[y][x] = 0
                else:
                    grey[y][x] = EDGE_GREY
    return full_w, full_h, grey, alpha


def write_png(path, width, height, grey, alpha=None):
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    lines = bytearray()
    for y in range(height):
        lines.append(0)  # no filter
        if alpha is None:
            lines += grey[y]
        else:
            row = bytearray(2 * width)
            row[0::2], row[1::2] = grey[y], alpha[y]
            lines += row
    colour_type = 0 if alpha is None else 4  # grey, or grey with alpha
    header = struct.pack(">IIBBBBB", width, height, 8, colour_type, 0, 0, 0)
    with open(path, "wb") as out:
        out.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header))
        out.write(chunk(b"IDAT", zlib.compress(bytes(lines), 9)) + chunk(b"IEND", b""))


def main():
    args = [a for a in sys.argv[1:] if a != "--frame"]
    if len(args) != 2:
        sys.exit(__doc__)
    width, height, rows = grey_rows(args[0])
    if "--frame" in sys.argv:
        write_png(args[1], *framed(width, height, rows))
    else:
        write_png(args[1], width, height, rows)


if __name__ == "__main__":
    main()
