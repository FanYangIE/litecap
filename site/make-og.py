#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""Render one social-share card per language into site/og/.

A link with no card is a grey rectangle in every chat window it lands in, and
that is where most of the first traffic will come from. The cards are built
here rather than in build.py because they need a browser: keeping the page
build free of that dependency means it still runs anywhere.

Usage:  python3 make-og.py           (rewrites site/og/*.png)
"""

import io
import os
import sys
import html
import shutil
import subprocess
import tempfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from langs import LANGS
from strings_en import EN
from strings_all import TRANSLATIONS

HERE = os.path.dirname(os.path.abspath(__file__))
CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
W, H = 1200, 630


def strings(code):
    return EN if code == "en" else dict(EN, **TRANSLATIONS[code])


def main():
    if not os.path.exists(CHROME):
        sys.exit(f"Chrome not found at {CHROME}")
    card = io.open(os.path.join(HERE, "og-card.html"), encoding="utf-8").read()
    outdir = os.path.join(HERE, "og")
    os.makedirs(outdir, exist_ok=True)

    tmp = tempfile.mkdtemp(prefix="litecap-og-")
    try:
        for code, _, _, direction in LANGS:
            s = strings(code)
            # The half of the title after the dash is already the plain-language
            # descriptor, in every language. No twentieth string to translate.
            desc = s["html_title"].split("—", 1)[1].strip()
            # Sentence case on the card, except where the first word is a brand
            # that owns its own capitalisation ("macOS ve Windows için ...").
            if desc[:1].islower() and desc.split()[0] not in ("macOS", "iOS"):
                desc = desc[0].upper() + desc[1:]
            # Likewise the last segment of the requirements line.
            free = s["hero_req"].split("·")[-1].strip()

            page = (card.replace("{dir}", direction)
                        .replace("{desc}", html.escape(desc))
                        .replace("{free}", html.escape(free)))
            src = os.path.join(tmp, f"{code}.html")
            io.open(src, "w", encoding="utf-8").write(page)

            dst = os.path.join(outdir, f"{code}.png")
            subprocess.run(
                [CHROME, "--headless", "--disable-gpu", "--hide-scrollbars",
                 f"--window-size={W},{H}", f"--screenshot={dst}",
                 f"file://{src}"],
                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)
            print(f"  og/{code}.png  {os.path.getsize(dst) // 1024} KB")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)

    _touch_icon()
    print(f"{len(LANGS)} cards -> og/")


ICON = """<!doctype html><meta charset="utf-8"><style>
html,body{margin:0;width:180px;height:180px;background:#2E9E4A;overflow:hidden}
svg{display:block;width:180px;height:180px}
</style>
<svg viewBox="0 0 32 32">
  <rect width="32" height="32" rx="0" fill="#2E9E4A"/>
  <g fill="#F6FAF5"><rect x="4.64" y="4.64" width="7.2" height="2.62"/><rect x="4.64" y="4.64" width="2.62" height="7.2"/><rect x="20.16" y="4.64" width="7.2" height="2.62"/><rect x="24.74" y="4.64" width="2.62" height="7.2"/><rect x="4.64" y="24.74" width="7.2" height="2.62"/><rect x="4.64" y="20.16" width="2.62" height="7.2"/><rect x="20.16" y="24.74" width="7.2" height="2.62"/><rect x="24.74" y="20.16" width="2.62" height="7.2"/></g>
</svg>"""


def _touch_icon():
    """iOS puts its own rounded mask over this, so it is drawn full-bleed --
    a second set of rounded corners inside the mask looks like a mistake."""
    tmp = tempfile.mkdtemp(prefix="litecap-icon-")
    try:
        src = os.path.join(tmp, "icon.html")
        io.open(src, "w", encoding="utf-8").write(ICON)
        dst = os.path.join(HERE, "apple-touch-icon.png")
        subprocess.run(
            [CHROME, "--headless", "--disable-gpu", "--hide-scrollbars",
             "--window-size=180,180", f"--screenshot={dst}", f"file://{src}"],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)
        print(f"  apple-touch-icon.png  {os.path.getsize(dst) // 1024} KB")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
