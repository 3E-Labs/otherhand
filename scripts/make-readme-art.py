#!/usr/bin/env python3
"""Builds docs/images/triple-e-banner.jpg for the README: the locked Triple E canon hero
(the picture is used as it is, nothing is drawn on or over him) on the left, and otherhand's own
screens on the right, drawn by the app's screenshot mode (`otherhand-app --screenshot FILE NAME`).
The studio colour of the picture is continued to the right so the screens sit on the same wall.
Needs: pip install pillow numpy.
Usage: scripts/make-readme-art.py HERO.jpg VIEWER.png DEVICES.png OUT.jpg
"""
import sys
import numpy as np
from PIL import Image, ImageDraw, ImageFilter

hero_path, viewer_path, devices_path, out_path = sys.argv[1:5]
H, W = 900, 1760
hero = Image.open(hero_path).convert("RGB")
hero = hero.resize((round(hero.width * H / hero.height), H), Image.LANCZOS)
hw = hero.width
a = np.asarray(hero).astype(float)
edge = a[:, -6:, :].mean(axis=1)
k = 61
edge = np.stack([np.convolve(np.pad(edge[:, i], (k // 2, k // 2), mode="edge"), np.ones(k) / k, mode="valid") for i in range(3)], axis=1)
canvas = np.zeros((H, W, 3))
canvas[:, :hw, :] = a
canvas[:, hw:, :] = edge[:, None, :] * (1 - 0.05 * np.linspace(0, 1, W - hw)[None, :, None])
img = Image.fromarray(canvas.clip(0, 255).astype("uint8"))


def place(im, pos, radius=26, offset=(0, 18), opacity=70):
    sh = Image.new("RGBA", (im.width + 4 * radius, im.height + 4 * radius), (0, 0, 0, 0))
    ImageDraw.Draw(sh).rounded_rectangle((2 * radius, 2 * radius, 2 * radius + im.width, 2 * radius + im.height), 12, fill=(20, 20, 40, opacity))
    sh = sh.filter(ImageFilter.GaussianBlur(radius))
    img.paste(sh, (pos[0] - 2 * radius + offset[0], pos[1] - 2 * radius + offset[1]), sh)
    mask = Image.new("L", im.size, 0)
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, im.width - 1, im.height - 1), 12, fill=255)
    img.paste(im.convert("RGB"), pos, mask)


viewer = Image.open(viewer_path).convert("RGB")
viewer = viewer.resize((780, round(viewer.height * 780 / viewer.width)), Image.LANCZOS)
devices = Image.open(devices_path).convert("RGB").crop((0, 0, 760, 720))
devices = devices.resize((440, round(720 * 440 / 760)), Image.LANCZOS)
place(viewer, (hw + 60, 110))
place(devices, (W - 440 - 50, 330))
img.save(out_path, quality=88)
print("wrote", out_path, img.size)
