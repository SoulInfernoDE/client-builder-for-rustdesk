#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
# SPDX-FileCopyrightText: 2026 SoulInfernoDE
"""Renders the app icon (a screen with a wrench-like accent) as PNG files.

Pure standard library so it runs anywhere: python3 scripts/make-icons.py
"""
import os
import struct
import sys
import zlib

OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "app", "src-tauri", "icons")
SIZES = {"32x32.png": 32, "128x128.png": 128, "128x128@2x.png": 256, "icon.png": 512}

BG = (31, 111, 235)
FG = (255, 255, 255)
ACCENT = (255, 196, 61)


def rounded_rect(x, y, x0, y0, x1, y1, r):
    """True when (x, y) lies inside the rounded rectangle."""
    if x < x0 or x > x1 or y < y0 or y > y1:
        return False
    cx = min(max(x, x0 + r), x1 - r)
    cy = min(max(y, y0 + r), y1 - r)
    return (x - cx) ** 2 + (y - cy) ** 2 <= r * r


def pixel(u, v):
    """Colour at normalised coordinates (0..1), RGBA."""
    if not rounded_rect(u, v, 0.02, 0.02, 0.98, 0.98, 0.2):
        return (0, 0, 0, 0)
    # Screen frame and display.
    if rounded_rect(u, v, 0.17, 0.22, 0.83, 0.66, 0.05):
        if rounded_rect(u, v, 0.22, 0.27, 0.78, 0.61, 0.02):
            # Accent: a small "custom" badge in the lower right of the display.
            if (u - 0.66) ** 2 + (v - 0.5) ** 2 <= 0.075 ** 2:
                return ACCENT + (255,)
            return BG + (255,)
        return FG + (255,)
    # Stand.
    if 0.45 <= u <= 0.55 and 0.66 <= v <= 0.74:
        return FG + (255,)
    if rounded_rect(u, v, 0.33, 0.73, 0.67, 0.79, 0.03):
        return FG + (255,)
    return BG + (255,)


def render(size, ss=4):
    rows = []
    for y in range(size):
        row = bytearray([0])  # filter type: none
        for x in range(size):
            acc = [0, 0, 0, 0]
            for sy in range(ss):
                for sx in range(ss):
                    c = pixel((x + (sx + 0.5) / ss) / size, (y + (sy + 0.5) / ss) / size)
                    a = c[3]
                    for i in range(3):
                        acc[i] += c[i] * a
                    acc[3] += a
            n = ss * ss
            alpha = acc[3] / n
            if acc[3]:
                row += bytes(int(acc[i] / acc[3]) for i in range(3))
            else:
                row += b"\0\0\0"
            row.append(int(alpha))
        rows.append(bytes(row))
    return b"".join(rows)


def png(size):
    def chunk(kind, data):
        c = kind + data
        return struct.pack(">I", len(data)) + c + struct.pack(">I", zlib.crc32(c) & 0xFFFFFFFF)

    ihdr = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr)
            + chunk(b"IDAT", zlib.compress(render(size), 9)) + chunk(b"IEND", b""))


def ico(sizes):
    """Windows icon with embedded PNG images (supported since Vista)."""
    images = [png(n) for n in sizes]
    header = struct.pack("<HHH", 0, 1, len(images))
    offset = 6 + 16 * len(images)
    entries = b""
    for n, data in zip(sizes, images):
        dim = 0 if n >= 256 else n
        entries += struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(data), offset)
        offset += len(data)
    return header + entries + b"".join(images)


def main():
    os.makedirs(OUT, exist_ok=True)
    for name, size in SIZES.items():
        with open(os.path.join(OUT, name), "wb") as f:
            f.write(png(size))
        print(name)
    with open(os.path.join(OUT, "icon.ico"), "wb") as f:
        f.write(ico([16, 24, 32, 48, 64, 128, 256]))
    print("icon.ico")
    return 0


if __name__ == "__main__":
    sys.exit(main())
