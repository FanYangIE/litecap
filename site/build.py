#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""Render the site in every language from one template and one string table.

Nineteen hand-maintained HTML files would disagree with each other by the third
edit. This keeps exactly one copy of the markup; a change to the wording is a
change in one place, in one language, and every page is rebuilt from it.

Usage:  python3 build.py [outdir]      (default: dist)
"""

import io
import os
import re
import sys
import html
import shutil
import json
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from langs import LANGS, MACHINE_ASSISTED, OG_LOCALE
from strings_en import EN
from strings_all import TRANSLATIONS

VERSION = "0.9.22"
MAC_FILE = f"LiteCap-{VERSION}.dmg"
WIN_FILE = f"LiteCap-{VERSION}-x64.exe"
# What the download button hands over. The bare executable stays published
# because that is what the self-updater fetches and swaps in place; a person
# arriving at the site gets the installer, which puts LiteCap somewhere it
# will survive a tidy-up of the Downloads folder.
WIN_SETUP_FILE = f"LiteCap-{VERSION}-setup.exe"
MAC_URL = f"/updates/macos/{MAC_FILE}"
WIN_URL = f"/updates/windows/{WIN_SETUP_FILE}"
WIN_UPDATE_URL = f"/updates/windows/{WIN_FILE}"
SITE = "https://litecap.app"
# Credited in the footer of every page.
AUTHOR_NAME = "Fan Yang"
AUTHOR_URL = "https://fanyang.me"
# The source code, linked from the footer of every page.
REPO_URL = "https://github.com/FanYangIE/litecap"
# Where user feedback goes. One place, so it cannot end up spelled two ways.
FEEDBACK_EMAIL = "imfan.yang@gmail.com"

# Cloudflare Web Analytics. It is here instead of Google Analytics because it
# writes nothing to the visitor's browser -- no cookie, no local storage, no
# fingerprint -- so the site owes no consent banner under the ePrivacy rules
# the company is bound by, and the privacy page stays true.
#
# The token is not a secret: it is served in the page source of every site
# that uses it. Empty leaves the beacon out altogether, so a build without one
# is still a whole site; the build says so rather than failing.
CF_BEACON_TOKEN = "f76e224939204931b71e430e02ee5223"


def human_size(path):
    """Real sizes, read off the artefacts. A download page that says 870 KB
    next to a 1.2 MB file is a small lie that costs more than it saves."""
    try:
        n = os.path.getsize(path)
    except OSError:
        return None
    size = f"{round(n / 1024)}&nbsp;KB" if n < 1024 * 1024 else f"{n / 1048576:.1f}&nbsp;MB"
    # Isolated, or bidi reorders "869 KB" into "KB 869" on the Arabic page.
    return f'<bdi dir="ltr">{size}</bdi>' 


def webp_size(path):
    """Width and height out of a WebP header.

    The pictures are remade whenever the app's interface changes, and a
    `width`/`height` pair left behind in the markup would reserve the wrong
    box and make the page jump as each one loads. Reading them here means the
    markup cannot fall out of step with the files. No decoder needed: the
    dimensions are in the first few dozen bytes.
    """
    data = io.open(path, "rb").read(32)
    if data[:4] != b"RIFF" or data[8:12] != b"WEBP":
        raise SystemExit(f"{path} is not a WebP file")
    chunk = data[12:16]
    if chunk == b"VP8 ":          # lossy: 14-bit dimensions after the sync code
        w = int.from_bytes(data[26:28], "little") & 0x3FFF
        h = int.from_bytes(data[28:30], "little") & 0x3FFF
    elif chunk == b"VP8L":        # lossless: 14 bits each, packed
        bits = int.from_bytes(data[21:25], "little")
        w = (bits & 0x3FFF) + 1
        h = ((bits >> 14) & 0x3FFF) + 1
    elif chunk == b"VP8X":        # extended: 24-bit canvas size
        w = int.from_bytes(data[24:27], "little") + 1
        h = int.from_bytes(data[27:30], "little") + 1
    else:
        raise SystemExit(f"{path}: unknown WebP chunk {chunk!r}")
    return w, h


def shot_sizes(here):
    """`{markup_w}`, `{markup_h}` and so on, for every picture in shots/."""
    folder = os.path.join(here, "shots")
    out = {}
    for name in sorted(os.listdir(folder)) if os.path.isdir(folder) else []:
        stem, ext = os.path.splitext(name)
        if ext == ".webp":
            width, height = webp_size(os.path.join(folder, name))
            out[f"{stem}_w"], out[f"{stem}_h"] = width, height
    return out


def url_for(path):
    return "/" if not path else f"/{path}/"


def hreflang_block(current):
    """Every language points at every other, plus x-default at the root.
    Without this each translation looks to a search engine like a separate,
    thinner site rather than one site in many languages."""
    out = []
    for code, path, _, _ in LANGS:
        out.append(f'<link rel="alternate" hreflang="{code}" href="{SITE}{url_for(path)}">')
    out.append(f'<link rel="alternate" hreflang="x-default" href="{SITE}/">')
    out.append(f'<link rel="canonical" href="{SITE}{url_for(current)}">')
    return "\n".join(out)


def social_block(code, path, title, desc):
    """Open Graph and the Twitter card. Without these a shared link is a grey
    rectangle with a URL in it, which is most of the first impressions this
    project will get. The card image is per language, so a link posted in a
    Japanese channel does not preview in English."""
    url = f"{SITE}{url_for(path)}"
    img = f"{SITE}/og/{code}.png"
    out = [
        '<meta property="og:type" content="website">',
        '<meta property="og:site_name" content="LiteCap">',
        f'<meta property="og:url" content="{url}">',
        f'<meta property="og:title" content="{html.escape(title)}">',
        f'<meta property="og:description" content="{html.escape(desc)}">',
        f'<meta property="og:image" content="{img}">',
        '<meta property="og:image:width" content="1200">',
        '<meta property="og:image:height" content="630">',
        f'<meta property="og:image:alt" content="{html.escape(title)}">',
        f'<meta property="og:locale" content="{OG_LOCALE[code]}">',
    ]
    for other, _, _, _ in LANGS:
        if other != code:
            out.append(f'<meta property="og:locale:alternate" '
                       f'content="{OG_LOCALE[other]}">')
    out += [
        '<meta name="twitter:card" content="summary_large_image">',
        f'<meta name="twitter:title" content="{html.escape(title)}">',
        f'<meta name="twitter:description" content="{html.escape(desc)}">',
        f'<meta name="twitter:image" content="{img}">',
    ]
    return "\n".join(out)


def jsonld_block(code, path, desc):
    """One SoftwareApplication entity. Deliberately no aggregateRating: there
    are no ratings, and inventing them to win a star in the results is exactly
    the kind of thing this page spends its download section disclaiming."""
    data = {
        "@context": "https://schema.org",
        "@type": "SoftwareApplication",
        "name": "LiteCap",
        "description": desc,
        "url": f"{SITE}{url_for(path)}",
        "applicationCategory": "UtilitiesApplication",
        "applicationSubCategory": "Screenshot tool",
        "operatingSystem": "macOS 13 or later, Windows 10, Windows 11",
        "softwareVersion": VERSION,
        "downloadUrl": [f"{SITE}{MAC_URL}", f"{SITE}{WIN_URL}"],
        "image": f"{SITE}/og/{code}.png",
        "inLanguage": [c for c, _, _, _ in LANGS],
        "isAccessibleForFree": True,
        "license": "https://opensource.org/license/mit",
        "offers": {"@type": "Offer", "price": "0", "priceCurrency": "USD"},
    }
    return ('<script type="application/ld+json">'
            + json.dumps(data, ensure_ascii=False, separators=(",", ":"))
            + "</script>")


def sitemap(lastmod):
    """Every page, each listing every translation. Google reads the alternates
    here as well as in the pages themselves; giving both makes it far less
    likely that one language is picked up and the other eighteen are not."""
    alts = "".join(
        f'<xhtml:link rel="alternate" hreflang="{c}" href="{SITE}{url_for(p)}"/>'
        for c, p, _, _ in LANGS
    ) + f'<xhtml:link rel="alternate" hreflang="x-default" href="{SITE}/"/>'
    urls = "".join(
        f"<url><loc>{SITE}{url_for(p)}</loc>"
        f"<lastmod>{lastmod}</lastmod>"
        f"<changefreq>monthly</changefreq>"
        f"<priority>{'1.0' if not p else '0.8'}</priority>"
        f"{alts}</url>"
        for _, p, _, _ in LANGS
    )
    return ('<?xml version="1.0" encoding="UTF-8"?>\n'
            '<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9" '
            'xmlns:xhtml="http://www.w3.org/1999/xhtml">'
            + urls + "</urlset>\n")


# /updates/ is deliberately not disallowed here: the download buttons and the
# structured data both point into it, and blocking a crawler from the very URL
# a page advertises is worse than letting it fetch a 700 KB file now and then.
# Keeping those files out of the results is nginx's job (X-Robots-Tag: noindex).
ROBOTS = f"""User-agent: *
Allow: /

Sitemap: {SITE}/sitemap.xml
"""


def analytics_block(token):
    """The Cloudflare beacon, or nothing at all.

    A module script, which is what Cloudflare hands out and which browsers
    defer by default: the tag must never sit between the page and its first
    paint, and a visitor who blocks it must lose only the count.
    """
    if not token:
        return ""
    if not re.fullmatch(r"[0-9a-f]{32}", token):
        # A token pasted with a stray quote or half a word missing would ship
        # a beacon that silently counts nothing, and nothing would ever say so.
        raise SystemExit(f"CF_BEACON_TOKEN is not 32 hex characters: {token!r}")
    return ('<script type="module" src="https://static.cloudflareinsights.com/beacon.min.js" '
            f'data-cf-beacon=\'{{"token": "{token}"}}\'></script>')


def langpicker(current_code, label):
    """A plain <select>, which works on a phone and needs no styling to be
    legible. Navigating it does take a script, so the same list is emitted a
    second time as plain links, revealed by a <noscript> rule in the head."""
    opts, links = [], []
    for code, path, endonym, _ in LANGS:
        href = url_for(path)
        sel = " selected" if code == current_code else ""
        opts.append(f'<option value="{href}"{sel}>{endonym}</option>')
        links.append(endonym if code == current_code
                     else f'<a href="{href}">{endonym}</a>')
    return (
        f'<select aria-label="{html.escape(label)}" '
        'onchange="if(this.value)location.href=this.value">'
        + "".join(opts)
        + "</select>"
        + '<span class="nojs">' + " · ".join(links) + "</span>"
    )


# `str.format` cannot be used: the stylesheet is full of braces and every
# `{color:...}` in it would be read as a field. Substituting only the names we
# know about leaves CSS alone, because no CSS block matches a bare identifier.
PLACEHOLDER = re.compile(r"\{([a-z][a-z0-9_]*)\}")


def render(template, values):
    out = template
    for key, value in values.items():
        out = out.replace("{" + key + "}", str(value))
    left = {m.group(1) for m in PLACEHOLDER.finditer(out)}
    # A leftover placeholder means the template asks for a string the table
    # does not have -- it would ship as a literal "{foo}" on the page.
    unresolved = left - {"color", "prop"}
    if unresolved:
        raise SystemExit(f"unresolved placeholders: {sorted(unresolved)}")
    return out


def build(outdir="dist"):
    template = io.open("template.html", encoding="utf-8").read()
    here = os.path.dirname(os.path.abspath(__file__))
    mac_size = human_size(os.path.join(here, "..", "target", "release", MAC_FILE)) or "—"
    win_size = human_size(os.path.join(here, "..", "target", "release", WIN_SETUP_FILE)) or "—"

    shots = shot_sizes(here)

    written = []
    for code, path, endonym, direction in LANGS:
        s = dict(EN)
        s.update(TRANSLATIONS.get(code, {}))

        missing = [k for k in EN if k not in TRANSLATIONS.get(code, {})] if code != "en" else []

        # Interpolate the strings that carry markup of their own.
        # The word, not the glyph: "Shift" is printed on the key on both
        # platforms, and ⇧ alone reads as a Mac-only instruction.
        s["k5"] = s["k5"].replace("{shift}", "<kbd>Shift</kbd>")
        # Each platform's own spelling for the two adjustment modifiers, so a
        # Mac reader is never told to hold a key their keyboard does not have.
        s["k7"] = (s["k7"]
                   .replace("{grow}", "<kbd>⌘</kbd>&nbsp;/&nbsp;<kbd>Ctrl</kbd>")
                   .replace("{shrink}", "<kbd>Shift</kbd>"))
        s["k8"] = s["k8"].replace("{shift}", "<kbd>Shift</kbd>")
        # The name is isolated like the address: Latin text inside an Arabic
        # sentence would otherwise be reordered around it.
        s["foot_made_by"] = s["foot_made_by"].replace(
            "{author}", f'<a href="{AUTHOR_URL}"><bdi dir="ltr">{AUTHOR_NAME}</bdi></a>')
        s["warn_sums"] = (
            s["warn_sums"]
            .replace("{mac_manifest}", f'<a href="/updates/macos/release.txt">{s["warn_mac_manifest"]}</a>')
            .replace("{win_manifest}", f'<a href="/updates/windows/release.txt">{s["warn_win_manifest"]}</a>')
        )

        banner = ""
        if code in MACHINE_ASSISTED:
            banner = f'  <div class="mtbar">{s["mt_notice"]}</div>'

        values = dict(s)
        values.update(
            lang=code,
            dir=direction,
            version=VERSION,
            repo=REPO_URL,
            email=FEEDBACK_EMAIL,
            mac_url=MAC_URL,
            win_url=WIN_URL,
            mac_size=mac_size,
            win_size=win_size,
            hreflang=hreflang_block(path),
            social=social_block(code, path, s["html_title"], s["meta_desc"]),
            jsonld=jsonld_block(code, path, s["meta_desc"]),
            langpicker=langpicker(code, s["lang_label"]),
            mt_banner=banner,
            analytics=analytics_block(CF_BEACON_TOKEN),
            **shots,
        )
        page = render(template, values)

        target = os.path.join(outdir, path) if path else outdir
        os.makedirs(target, exist_ok=True)
        io.open(os.path.join(target, "index.html"), "w", encoding="utf-8").write(page)
        written.append((code, url_for(path), len(missing)))

    # Everything the pages reference ships with them, so that dist/ is the
    # whole site and a deploy never depends on what is already on the server.
    for name in ("favicon.svg", "apple-touch-icon.png"):
        src = os.path.join(here, name)
        if os.path.exists(src):
            shutil.copy2(src, os.path.join(outdir, name))
    for folder in ("og", "shots"):
        src = os.path.join(here, folder)
        if os.path.isdir(src):
            shutil.copytree(src, os.path.join(outdir, folder), dirs_exist_ok=True)

    # lastmod is the newest source file, not the moment of the build: a rebuild
    # that changed nothing must not tell a crawler the page is new.
    newest = max(os.path.getmtime(os.path.join(here, f))
                 for f in ("template.html", "build.py",
                           "strings_en.py", "strings_all.py", "langs.py"))
    lastmod = time.strftime("%Y-%m-%d", time.gmtime(newest))

    io.open(os.path.join(outdir, "sitemap.xml"), "w",
            encoding="utf-8").write(sitemap(lastmod))
    io.open(os.path.join(outdir, "robots.txt"), "w",
            encoding="utf-8").write(ROBOTS)

    # IndexNow: Bing, Yandex and Seznam accept a push instead of waiting for a
    # crawl, and ask only that the key be readable at the site root. Google
    # does not take part, so it still has to be told through Search Console.
    key = os.path.join(here, "indexnow.key")
    if os.path.exists(key):
        k = io.open(key, encoding="utf-8").read().strip()
        io.open(os.path.join(outdir, f"{k}.txt"), "w", encoding="utf-8").write(k)

    return written


if __name__ == "__main__":
    out = sys.argv[1] if len(sys.argv) > 1 else "dist"
    rows = build(out)
    print(f"{len(rows)} pages -> {out}/")
    if not CF_BEACON_TOKEN:
        print("  no CF_BEACON_TOKEN: the pages carry no analytics beacon")
    incomplete = [(c, n) for c, _, n in rows if n]
    for code, n in incomplete:
        print(f"  {code}: {n} strings still fall back to English")
    if not incomplete:
        print("  every language complete")
