#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""Render the pictures of LiteCap at work that the site shows, into site/shots/.

The overlay cannot be photographed. It is a window at `NSScreenSaverWindowLevel`,
and a screen capture taken while it is up comes back with the desktop underneath
and none of LiteCap on top. So each picture is assembled instead:

  1. Chrome renders the page that will be inside the window.
  2. Chrome renders the desktop: a wallpaper, a window frame, that page in it.
  3. `site_shots` — the real overlay renderer, behind the `shots` feature —
     draws the selection, the marks, the toolbar and the magnifier over it,
     through the same calls the overlay makes on a real capture. Every pixel
     of the interface in these pictures comes from the code that draws it.
  4. The result is scaled to what the page serves and encoded as WebP.

Everything is in desktop units (CSS pixels at 1x); the whole pipeline runs at
2x, so a shot is Retina-sharp at the width the page lays it out.

Usage:  python3 make-shots.py [name ...]      (default: all of them)
"""

import io
import os
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
SRC = os.path.join(HERE, "shotsrc")
OUT = os.path.join(HERE, "shots")

CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
CARGO = os.path.expanduser("~/.cargo/bin/cargo")
SHOTS_BIN = os.path.join(ROOT, "target", "release", "examples", "site_shots")

SCALE = 2
DESKTOP = (1440, 900)
# The window: a title bar and a page under it, left where the marks and the
# toolbar both have room.
WINDOW = {"x": 140, "y": 62, "w": 1160, "bar": 38, "h": 700}

# The width the page serves. The layout never shows a shot wider than 940 CSS
# pixels, so this is a 2x image on any display that has the pixels for it.
# The sample document, and the two places in it a window is scrolled to: the
# table of addresses, and the colour swatches under it.
DOCUMENT_HEIGHT = 1400
OWNERS_TABLE = 330
PALETTE = 530

SERVED_WIDTH = 1880
WEBP_QUALITY = "84"


def chrome(url, width, height, out):
    subprocess.run(
        [CHROME, "--headless=new", "--disable-gpu", "--hide-scrollbars",
         f"--force-device-scale-factor={SCALE}", "--virtual-time-budget=3000",
         f"--window-size={width},{height}", f"--screenshot={out}", url],
        check=True, capture_output=True,
    )
    return out


def page_shot(tmp, name, source, height, url_fragment=""):
    """The page that goes in the window, rendered at the window's width."""
    out = os.path.join(tmp, f"{name}-page.png")
    return chrome(f"file://{source}{url_fragment}", WINDOW["w"], height, out)


def desktop_shot(tmp, name, page, url, offset=0):
    """Wallpaper, window frame, and the page inside it.

    `offset` scrolls the page within the window, in desktop units, which is how
    one rendered page serves as two different windows.
    """
    template = io.open(os.path.join(SRC, "desktop.html"), encoding="utf-8").read()
    html = (template
            .replace("{dw}", str(DESKTOP[0])).replace("{dh}", str(DESKTOP[1]))
            .replace("{wx}", str(WINDOW["x"])).replace("{wy}", str(WINDOW["y"]))
            .replace("{ww}", str(WINDOW["w"])).replace("{ch}", str(WINDOW["h"]))
            .replace("{url}", url)
            .replace("{page}", os.path.basename(page))
            .replace("object-position:top left", f"object-position:0 -{offset}px"))
    path = os.path.join(tmp, f"{name}-desktop.html")
    io.open(path, "w", encoding="utf-8").write(html)
    return chrome(f"file://{path}", DESKTOP[0], DESKTOP[1],
                  os.path.join(tmp, f"{name}-desktop.png"))


def overlay(tmp, name, desktop_png, scene):
    """Hand the desktop to the overlay renderer, get the finished picture back.

    Raw BGRA in and a PNG out, so the Rust side needs no image decoder.
    """
    from PIL import Image

    image = Image.open(desktop_png).convert("RGBA")
    raw = os.path.join(tmp, f"{name}.bgra")
    io.open(raw, "wb").write(image.tobytes("raw", "BGRA"))

    out = os.path.join(tmp, f"{name}-overlay.png")
    subprocess.run(
        [SHOTS_BIN, raw, str(image.width), str(image.height),
         os.path.join(SRC, scene), out],
        check=True,
    )
    return out


def serve(source, name, width=SERVED_WIDTH, crop=None):
    """Cut out what the page shows, scale it to the width it serves, encode it.

    `crop` is in desktop units, like everything else. The pictures beside the
    feature text are shown about half as wide as the one at the top, so they
    are cropped to the part that is worth looking at rather than scaled down
    until the toolbar is a smudge.
    """
    from PIL import Image

    image = Image.open(source).convert("RGB")
    if crop:
        x, y, w, h = (v * SCALE for v in crop)
        image = image.crop((x, y, x + w, y + h))
    if image.width != width:
        height = round(image.height * width / image.width)
        image = image.resize((width, height), Image.LANCZOS)
    scaled = os.path.join(tempfile.gettempdir(), f"litecap-{name}.png")
    image.save(scaled)

    os.makedirs(OUT, exist_ok=True)
    target = os.path.join(OUT, f"{name}.webp")
    subprocess.run(["cwebp", "-q", WEBP_QUALITY, "-m", "6", "-sharp_yuv",
                    scaled, "-o", target], check=True, capture_output=True)
    os.unlink(scaled)
    print(f"  {name}.webp  {image.width}x{image.height}  "
          f"{os.path.getsize(target) / 1024:.0f} KB")
    return target


# --- the pictures -----------------------------------------------------------

def shot_markup(tmp):
    """Marks on a document: the toolbar, the crop frame, numbered markers."""
    page = page_shot(tmp, "markup", os.path.join(SRC, "document.html"),
                     DOCUMENT_HEIGHT)
    desktop = desktop_shot(tmp, "markup", page, "example.com/design/sign-up-flow")
    return overlay(tmp, "markup", desktop, "markup.txt")


def shot_magnifier(tmp):
    """A selection being dragged, with the magnifier and its colour readout.

    The window is scrolled to the document's colour swatches, so the hex in
    the readout is one the picture itself can be checked against: it is the
    label printed under the swatch the crosshair is on.
    """
    page = page_shot(tmp, "magnifier", os.path.join(SRC, "document.html"),
                     DOCUMENT_HEIGHT)
    desktop = desktop_shot(tmp, "magnifier", page,
                           "example.com/design/sign-up-flow", offset=PALETTE)
    return overlay(tmp, "magnifier", desktop, "magnifier.txt")


def shot_mosaic(tmp):
    """The mosaic brush over the addresses in a table."""
    page = page_shot(tmp, "mosaic", os.path.join(SRC, "document.html"),
                     DOCUMENT_HEIGHT)
    desktop = desktop_shot(tmp, "mosaic", page,
                           "example.com/design/sign-up-flow", offset=OWNERS_TABLE)
    return overlay(tmp, "mosaic", desktop, "mosaic.txt")


def shot_backdrop(tmp):
    """What the backdrop export writes: padding, a rounded corner, a shadow.

    Not an overlay scene — this is the file itself, made by the same
    `beautify` code the Backdrop button runs, over a real capture. The capture
    The capture is the table from the same document the other pictures show,
    and the background under it is the one the export derived from that
    table's own edges — not a colour picked by hand.
    """
    from PIL import Image

    page = page_shot(tmp, "backdrop", os.path.join(SRC, "document.html"),
                     DOCUMENT_HEIGHT)
    crop = Image.open(page).convert("RGBA").crop(
        (150 * SCALE, 540 * SCALE, 1010 * SCALE, 786 * SCALE))
    raw = os.path.join(tmp, "backdrop.bgra")
    io.open(raw, "wb").write(crop.tobytes("raw", "BGRA"))

    out = os.path.join(tmp, "backdrop.png")
    subprocess.run(
        [CARGO, "run", "--release", "-q", "--example", "beautify_probe", "--",
         raw, str(crop.width), str(crop.height), out],
        check=True, cwd=ROOT,
    )
    return out


SHOTS = {
    "markup": (shot_markup, SERVED_WIDTH, (60, 34, 1320, 828)),
    "magnifier": (shot_magnifier, 1240, (320, 350, 740, 360)),
    "mosaic": (shot_mosaic, 1240, (330, 288, 790, 384)),
    "backdrop": (shot_backdrop, 1240, None),
}


def main():
    if not os.path.exists(CHROME):
        sys.exit(f"Chrome not found at {CHROME}")
    if not os.path.exists(SHOTS_BIN):
        sys.exit("build the renderer first:\n"
                 "  cargo build --release -p litecap-platform "
                 "--features shots --example site_shots")

    wanted = sys.argv[1:] or list(SHOTS)
    unknown = [name for name in wanted if name not in SHOTS]
    if unknown:
        sys.exit(f"no such shot: {', '.join(unknown)}")

    tmp = tempfile.mkdtemp(prefix="litecap-shots-")
    for name in wanted:
        make, width, crop = SHOTS[name]
        serve(make(tmp), name, width, crop)
    print(f"working files in {tmp}")


if __name__ == "__main__":
    main()
