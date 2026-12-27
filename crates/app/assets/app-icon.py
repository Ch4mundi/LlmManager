#!/usr/bin/env python3
"""Draws the icon of the app: the chip of the menu bar with its play sign, white on one color.

Usage: app-icon.py           writes AppIcon.icns next to this script
       app-icon.py <folder>  writes the single pictures as PNG files to look at

A full square without rounded corners and without a shadow: macOS cuts the corners, makes it a
little smaller and adds the light itself. An icon that has all this already would get it twice.

The picture with 32 pixels, for 16 points, is another drawing: the chip is larger and its pins are
thicker, or they would only be a gray shadow. Only needs Python itself, and `iconutil` of macOS for
the .icns file.
"""

import struct
import subprocess
import sys
import tempfile
import zlib
from pathlib import Path

BACKGROUND = (58, 88, 128)
CHIP = (255, 255, 255)

# Points and pixels per point. Without 16 and 32 points at one pixel per point: macOS 27 does not cut
# the corners of these two, and `iconutil` loses the last bytes of their blue, which gives a green
# line at the bottom. Without them, macOS makes a larger picture smaller, and that looks right.
SIZES = [(16, 2), (32, 2), (128, 1), (128, 2), (256, 1), (256, 2), (512, 1), (512, 2)]


# All shapes say how far a point is from their edge, in units of the drawing. Inside, it is negative.


def box(x, y, center_x, center_y, half_width, half_height, radius=0):
    dx = abs(x - center_x) - half_width + radius
    dy = abs(y - center_y) - half_height + radius
    outside = (max(dx, 0) ** 2 + max(dy, 0) ** 2) ** 0.5
    return outside + min(max(dx, dy), 0) - radius


def play(x, y, left, right, half_height):
    """A triangle that points to the right, around the middle of the drawing"""
    width = right - left
    slope = (half_height * (right - x) / width - abs(y)) * width / (width**2 + half_height**2) ** 0.5
    return max(left - x, -slope)


def chip(x, y, corner, pin, pin_half_width, pin_end, sign):
    """The middle is at 0. `pin`: how far the pins are from the middle"""
    ax, ay = abs(x), abs(y)
    # From inside the body to the end of the pin
    along, half_length = (5 + pin_end) / 2, (pin_end - 5) / 2
    shape = min(
        box(x, y, 0, 0, 6, 6, corner),
        box(ax, ay, along, pin, half_length, pin_half_width),
        box(ax, ay, pin, along, pin_half_width, half_length),
    )
    return max(shape, -play(x, y, *sign))


def large(x, y):
    """The proportions of the menu bar icon"""
    return chip(x, y, 2, 2.5, 0.55, 8, (-1.9, 3.1, 3.2))


def small(x, y):
    return chip(x, y, 1.6, 2.6, 0.85, 8.2, (-2.3, 3.7, 3.8))


def picture(pixels):
    """The rows from top to bottom, red, green and blue"""
    # The chip takes about two thirds of the square.
    drawing, units = (small, 22.5) if pixels <= 32 else (large, 25)
    scale = pixels / units
    for row in range(pixels):
        line = bytearray()
        for column in range(pixels):
            x, y = ((at + 0.5) / scale - units / 2 for at in (column, row))
            part = min(max(0.5 - drawing(x, y) * scale, 0), 1)
            line += bytes(round(a + (b - a) * part) for a, b in zip(BACKGROUND, CHIP))
        yield bytes(line)


def png(pixels):
    def chunk(kind, data):
        checksum = zlib.crc32(kind + data)
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", checksum)

    header = struct.pack(">IIBBBBB", pixels, pixels, 8, 2, 0, 0, 0)
    # The colors are sRGB. Each row starts with the number of its filter: none.
    rows = b"".join(b"\0" + row for row in picture(pixels))
    return b"\x89PNG\r\n\x1a\n" + b"".join(
        [
            chunk(b"IHDR", header),
            chunk(b"sRGB", b"\0"),
            chunk(b"IDAT", zlib.compress(rows, 9)),
            chunk(b"IEND", b""),
        ]
    )


def write_all(folder):
    drawn = {}
    for points, scale in SIZES:
        pixels = points * scale
        if pixels not in drawn:
            drawn[pixels] = png(pixels)
        name = f"icon_{points}x{points}{'@2x' if scale == 2 else ''}.png"
        (folder / name).write_bytes(drawn[pixels])


if len(sys.argv) > 1:
    write_all(Path(sys.argv[1]))
else:
    with tempfile.TemporaryDirectory(suffix=".iconset") as folder:
        write_all(Path(folder))
        icns = Path(__file__).with_name("AppIcon.icns")
        subprocess.run(["/usr/bin/iconutil", "-c", "icns", "-o", icns, folder], check=True)
