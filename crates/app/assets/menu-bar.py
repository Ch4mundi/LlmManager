#!/usr/bin/env python3
"""Draws the icon for the menu bar: a chip that is empty (stopped), half full (loading) or full with
a play sign (running).

Usage: menu-bar.py                              writes the pictures of the app next to this script
       menu-bar.py <folder> [pixels per point]  writes PNG files to look at

The app gets the bare pixels (red, green, blue, opacity) at two pixels per point. A decoder for PNG
would make the program 3 MB larger.

The pictures only consist of black with more or less opacity, because macOS colors a template image
itself. Outer edges are on whole points, so they stay sharp on a screen without Retina, where macOS
makes the picture half as large. Only needs Python itself.
"""

import struct
import sys
import zlib
from pathlib import Path

POINTS = 18
# Samples in each direction for one pixel, for smooth edges
SAMPLES = 8


def rounded(x, y, low, high, radius):
    """Whether the point is in the rounded square from `low` to `high`."""
    if not (low <= x <= high and low <= y <= high):
        return False
    dx = max(low + radius - x, x - (high - radius), 0)
    dy = max(low + radius - y, y - (high - radius), 0)
    return dx * dx + dy * dy <= radius * radius


def pins(x, y):
    """Two on each side"""
    for along, across in ((x, y), (y, x)):
        if (1 <= across <= 3 or 15 <= across <= 17) and (6 <= along <= 7 or 11 <= along <= 12):
            return True
    return False


def body(x, y):
    return rounded(x, y, 3, 15, 2.5)


def outline(x, y):
    return pins(x, y) or body(x, y) and not rounded(x, y, 4.5, 13.5, 1)


def lower_half(x, y):
    return y >= 9 and body(x, y)


def play(x, y):
    return 7 <= x <= 12 and abs(y - 9) <= 3.25 * (12 - x) / 5


FORMS = {
    "stopped": outline,
    "loading": lambda x, y: outline(x, y) or lower_half(x, y),
    "running": lambda x, y: pins(x, y) or body(x, y) and not play(x, y),
}


def pixels(is_inside, scale):
    """The rows from top to bottom"""
    size = POINTS * scale
    for row in range(size):
        line = bytearray()
        for column in range(size):
            hits = sum(
                is_inside(
                    (column + (i + 0.5) / SAMPLES) / scale,
                    (row + (j + 0.5) / SAMPLES) / scale,
                )
                for i in range(SAMPLES)
                for j in range(SAMPLES)
            )
            line += bytes([0, 0, 0, round(255 * hits / SAMPLES**2)])
        yield bytes(line)


def png(is_inside, scale):
    def chunk(kind, data):
        checksum = zlib.crc32(kind + data)
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", checksum)

    size = POINTS * scale
    header = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    # Each row starts with the number of its filter: none.
    rows = b"".join(b"\0" + row for row in pixels(is_inside, scale))
    return b"\x89PNG\r\n\x1a\n" + b"".join(
        [chunk(b"IHDR", header), chunk(b"IDAT", zlib.compress(rows, 9)), chunk(b"IEND", b"")]
    )


for name, is_inside in FORMS.items():
    if len(sys.argv) > 1:
        scale = int(sys.argv[2]) if len(sys.argv) > 2 else 2
        (Path(sys.argv[1]) / f"menu-bar-{name}.png").write_bytes(png(is_inside, scale))
    else:
        file = Path(__file__).with_name(f"menu-bar-{name}.rgba")
        file.write_bytes(b"".join(pixels(is_inside, 2)))
