#!/usr/bin/env python3
"""Turn a screen saved by the tests into a PNG.

    PAPERTERM_TEST_DUMP=/tmp/screens cargo test
    tools/dump2png.py /tmp/screens/readme-landscape-2160x1620.rgb565 landscape.png

The tests save each screen as raw RGB565 in a file whose name ends in
-WIDTHxHEIGHT.rgb565. Needs nothing but Python's standard library.
"""

import re
import struct
import sys
import zlib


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


def write_png(path, width, height, rows):
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    lines = b"".join(b"\0" + row for row in rows)  # each row unfiltered
    header = struct.pack(">IIBBBBB", width, height, 8, 0, 0, 0, 0)  # 8-bit grey
    with open(path, "wb") as out:
        out.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header))
        out.write(chunk(b"IDAT", zlib.compress(lines, 9)) + chunk(b"IEND", b""))


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    write_png(sys.argv[2], *grey_rows(sys.argv[1]))


if __name__ == "__main__":
    main()
