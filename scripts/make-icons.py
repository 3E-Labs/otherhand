#!/usr/bin/env python3
"""Draws the otherhand icon set into assets/logo from the 3E mark.

The icon follows the 3E Labs tool icon rules: an ink tile with rounded corners, the 3E
mark in paper in the middle, and one cobalt glyph that says what the tool does. For
otherhand the glyph is the corners of a screen with a pointer arrow inside it: one
computer's pointer on another computer's screen. At 64 px and below the frame and the
pointer are dropped and the mark is made heavier.

Needs: pip install cairosvg pillow (pillow is only used to check the files it writes).
Run from the repository root:  python3 scripts/make-icons.py
Writes assets/logo/otherhand.svg (the master), otherhand-<size>.png, otherhand.ico
(Windows) and otherhand.icns (macOS).
"""
import pathlib
import re
import struct
import cairosvg

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "assets/logo"
MARK_SVG = ROOT / "crates/rd-gui/assets/mark/logo-3e-vector.svg"
MARK = re.search(r'<path d="([^"]+)"', MARK_SVG.read_text()).group(1)
INK, PAPER, COBALT = "#0B0B0C", "#FAFAF8", "#1F3CFF"
# the mark's own drawing box: x, y, width, height
MX, MY, MW, MH = 329, 529, 1321, 1022


def mark(cx, cy, width, thicken=0.0):
    scale = width / MW
    x, y = cx - width / 2, cy - MH * scale / 2
    stroke = f' stroke="{PAPER}" stroke-width="{thicken / scale}" stroke-linejoin="round"' if thicken else ""
    return (f'<g transform="translate({x:.2f} {y:.2f}) scale({scale:.5f}) translate({-MX} {-MY})">'
            f'<path d="{MARK}" fill="{PAPER}"{stroke}/></g>')


def frame(inset=62, arm=92, width=24):
    a, b = inset, 512 - inset
    corners = [
        f"M{a} {a + arm}V{a}H{a + arm}", f"M{b - arm} {a}H{b}V{a + arm}",
        f"M{b} {b - arm}V{b}H{b - arm}", f"M{a + arm} {b}H{a}V{b - arm}",
    ]
    return f'<path d="{" ".join(corners)}" fill="none" stroke="{COBALT}" stroke-width="{width}"/>'


def pointer(x, y, s=1.0):
    # a plain arrow pointer, tip at (x, y), about 125 units tall at s=1
    pts = [(0, 0), (0, 100), (26, 77), (45, 121), (67, 112), (48, 69), (82, 68)]
    d = "M" + "L".join(f"{x + px * s:.1f} {y + py * s:.1f}" for px, py in pts) + "Z"
    return (f'<path d="{d}" fill="{COBALT}" stroke="{PAPER}" stroke-width="{9 * s:.1f}" '
            f'stroke-linejoin="round"/>')


def svg(size):
    if size >= 64:
        body = frame() + mark(228, 222, 250, thicken=6) + pointer(268, 262, 1.5)
    else:
        body = mark(256, 256, 410, thicken=26 if size <= 24 else 16)
    return (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 512">'
            f'<rect width="512" height="512" rx="112" fill="{INK}"/>{body}</svg>\n')


def png(size, path):
    cairosvg.svg2png(bytestring=svg(size).encode(), write_to=str(path), output_width=size, output_height=size)


def write_ico(path, sizes):
    blobs = []
    for s in sizes:
        p = OUT / f"otherhand-{s}.png"
        blobs.append((s, p.read_bytes()))
    head = struct.pack("<HHH", 0, 1, len(blobs))
    offset = 6 + 16 * len(blobs)
    entries, data = b"", b""
    for s, b in blobs:
        entries += struct.pack("<BBBBHHII", s % 256, s % 256, 0, 0, 1, 32, len(b), offset + len(data))
        data += b
    path.write_bytes(head + entries + data)


def write_icns(path):
    # PNG-in-ICNS chunks: type -> pixel size
    chunks = [(b"icp4", 16), (b"icp5", 32), (b"icp6", 64), (b"ic07", 128), (b"ic08", 256),
              (b"ic09", 512), (b"ic10", 1024), (b"ic11", 32), (b"ic12", 64), (b"ic13", 256), (b"ic14", 512)]
    body = b""
    for t, s in chunks:
        b = (OUT / f"otherhand-{s}.png").read_bytes()
        body += t + struct.pack(">I", len(b) + 8) + b
    path.write_bytes(b"icns" + struct.pack(">I", len(body) + 8) + body)


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    (OUT / "otherhand.svg").write_text(svg(512))
    for s in [16, 24, 32, 48, 64, 128, 256, 512, 1024]:
        png(s, OUT / f"otherhand-{s}.png")
    write_ico(OUT / "otherhand.ico", [16, 24, 32, 48, 64, 128, 256])
    write_icns(OUT / "otherhand.icns")
    print("wrote", ", ".join(sorted(p.name for p in OUT.iterdir())))


main()
