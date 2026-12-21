#!/usr/bin/env python3
"""Regenerate the JBots icon set with Python 3 (standard library only)."""

from functools import lru_cache
from pathlib import Path
from struct import pack
from zlib import compress, crc32

ROOT = Path(__file__).resolve().parent
INDIGO = (28, 25, 70)
MINT = (97, 245, 190)
BLACK = (0, 0, 0)


def glyph(x, y):
    # The mark is drawn on a 16-unit grid. Keep the stem, dot and gap
    # aligned to whole pixels in the smallest application icon.
    dot = 4 <= x < 6 and 4 <= y < 6
    stem = 8 <= x < 11 and 4 <= y < 9
    terminal = 4 <= x < 7 and 8 <= y < 9
    bowl = y >= 9 and 0.25 <= (x - 7.5) ** 2 + (y - 9) ** 2 < 12.25
    return dot or stem or terminal or bowl


def tile(x, y):
    # Rounded square, corner radius 3.5 units.
    return max(3.5 - x, x - 12.5, 0) ** 2 + max(3.5 - y, y - 12.5, 0) ** 2 <= 12.25


def chunk(kind, data):
    return pack(">I", len(data)) + kind + data + pack(">I", crc32(kind + data))


@lru_cache(maxsize=None)
def png(size, tray=False, inset=0, tray_color=BLACK, tray_scale=1.5):
    # Supersample coverage in straight-alpha RGBA, without matte colors.
    samples = 4
    count = samples ** 2
    step = 16 / ((size - 2 * inset) * samples)
    coordinates = [(i + 0.5 - inset * samples) * step for i in range(size * samples)]
    rows = bytearray()
    for row in range(0, len(coordinates), samples):
        rows.append(0)  # PNG filter: None
        for col in range(0, len(coordinates), samples):
            ink = base = 0
            for y in coordinates[row:row + samples]:
                for x in coordinates[col:col + samples]:
                    if tray:
                        # Enlarge the same glyph and center its bounds.
                        ink += glyph((x - 8) / tray_scale + 7.5, (y - 8) / tray_scale + 8.25)
                    elif glyph(x, y):
                        ink += 1
                    else:
                        base += tile(x, y)
            total = ink + base
            rgb = tray_color if tray else BLACK
            if total and not tray:
                rgb = tuple((a * ink + b * base + total // 2) // total
                            for a, b in zip(MINT, INDIGO))
            rows.extend((*rgb, (255 * total + count // 2) // count))
    header = pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) +
            chunk(b"sRGB", b"\0") + chunk(b"IDAT", compress(rows, 9)) +
            chunk(b"IEND", b""))


def icns():
    frames = (
        (b"icp4", 16), (b"ic11", 32),   # 16 points at 1x and 2x
        (b"icp5", 32), (b"ic12", 64),   # 32 points
        (b"ic07", 128), (b"ic13", 256),  # 128 points
        (b"ic08", 256), (b"ic14", 512),  # 256 points
        (b"ic09", 512), (b"ic10", 1024),  # 512 points
    )
    # Use native legacy small-icon encodings when available on macOS.
    from shutil import which
    if which('iconutil'):
        from tempfile import TemporaryDirectory
        from subprocess import run
        with TemporaryDirectory() as tmp:
            folder = Path(tmp) / 'app.iconset'
            folder.mkdir()
            for points in (16, 32, 128, 256, 512):
                for scale in (1, 2):
                    size = points * scale
                    suffix = '@2x' if scale == 2 else ''
                    name = f'icon_{points}x{points}{suffix}.png'
                    (folder / name).write_bytes(png(size, inset=(size * 100 + 512) // 1024))
            run(['iconutil', '-c', 'icns', str(folder)], check=True)
            return folder.with_suffix('.icns').read_bytes()
    body = bytearray()
    for kind, size in frames:
        # Match the macOS reference tile (824 of 1024 px), aligned to whole pixels.
        frame = png(size, inset=(size * 100 + 512) // 1024)
        body.extend(pack(">4sI", kind, len(frame) + 8) + frame)
    return pack(">4sI", b"icns", len(body) + 8) + body


def ico():
    sizes = (16, 20, 24, 32, 40, 48, 64, 128, 256)
    directory = bytearray(pack("<HHH", 0, 1, len(sizes)))
    images = bytearray()
    offset = 6 + 16 * len(sizes)
    for size in sizes:
        frame = png(size)
        side = size % 256  # ICO encodes 256 as zero.
        directory.extend(pack("<BBBBHHII", side, side, 0, 0, 1, 32, len(frame), offset))
        images.extend(frame)
        offset += len(frame)
    return directory + images


if __name__ == "__main__":
    (ROOT / "app.png").write_bytes(png(1024))
    (ROOT / "tray.png").write_bytes(png(64, tray=True))
    (ROOT / "tray-linux.png").write_bytes(
        png(64, tray=True, tray_color=MINT, tray_scale=1.75)
    )
    (ROOT / "app.icns").write_bytes(icns())
    (ROOT / "app.ico").write_bytes(ico())
