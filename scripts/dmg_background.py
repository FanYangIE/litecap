#!/usr/bin/env python3
"""Draw the disk image's window background.

Generated rather than committed: a checked-in PNG is a binary blob nobody can
review, and the arrow has to line up with the icon positions in make-dmg.sh,
which are the script's variables. Writing the PNG by hand keeps the two
definitions of "where the icons are" in one place, and needs nothing beyond the
Python that ships with macOS.
"""

import struct
import sys
import zlib

# A very light, cool grey that reads as "background" on both appearances
# without fighting the icons.
TOP = (0xFA, 0xFA, 0xFC)
BOTTOM = (0xEC, 0xEC, 0xF1)
ARROW = (0xB8, 0xB8, 0xC2)


def blend(a, b, t):
    return tuple(round(x + (y - x) * t) for x, y in zip(a, b))


def draw(width, height, app_x, app_y, dest_x, dest_y, scale):
    """Return a scale-times-size RGB pixel buffer as a list of bytearrays."""
    w, h = width * scale, height * scale
    rows = []
    for y in range(h):
        rows.append(bytearray(blend(TOP, BOTTOM, y / max(h - 1, 1)) * w))

    # Finder's y grows upward from the bottom of the window; images grow down.
    def put(x, y, colour, alpha=1.0):
        if 0 <= x < w and 0 <= y < h:
            o = x * 3
            row = rows[y]
            for i in range(3):
                row[o + i] = round(row[o + i] * (1 - alpha) + colour[i] * alpha)

    cy = (height - app_y) * scale
    # The shaft runs between the two icons, clear of both.
    gap = 34 * scale
    x0 = app_x * scale + gap
    x1 = dest_x * scale - gap
    thickness = max(2 * scale, 2)
    head = 11 * scale

    half_thickness = thickness // 2
    for x in range(x0, x1 - head):
        for t in range(-half_thickness, half_thickness + 1):
            # The outermost row is drawn at half strength, so the line has a
            # soft edge instead of looking like a scanline.
            edge = abs(t) == half_thickness
            put(x, cy + t, ARROW, 0.5 if edge else 1.0)

    # A solid triangular head, drawn as shrinking vertical spans.
    for i in range(head):
        half = round((head - i) * 0.85)
        for t in range(-half, half + 1):
            put(x1 - head + i, cy + t, ARROW)

    return w, h, rows


def write_png(path, w, h, rows):
    raw = bytearray()
    for row in rows:
        raw.append(0)  # filter: none
        raw.extend(row)

    def chunk(tag, data):
        return (
            struct.pack(">I", len(data))
            + tag
            + data
            + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)
        )

    png = b"\x89PNG\r\n\x1a\n"
    png += chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
    png += chunk(b"IDAT", zlib.compress(bytes(raw), 9))
    png += chunk(b"IEND", b"")
    with open(path, "wb") as handle:
        handle.write(png)


def main():
    (width, height, app_x, app_y, dest_x, dest_y) = (int(v) for v in sys.argv[1:7])
    one_x, two_x = sys.argv[7], sys.argv[8]
    for path, scale in ((one_x, 1), (two_x, 2)):
        w, h, rows = draw(width, height, app_x, app_y, dest_x, dest_y, scale)
        write_png(path, w, h, rows)


if __name__ == "__main__":
    main()
