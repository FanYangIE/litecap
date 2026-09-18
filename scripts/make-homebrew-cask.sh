#!/usr/bin/env bash
# Generate the Homebrew cask for the current version.
#
# Usage:
#   scripts/make-homebrew-cask.sh [--dmg PATH] [--out PATH]
#
# Homebrew is the cheapest thing that can be done about the install path while
# the app is unsigned: `brew install --cask litecap` replaces "download a DMG,
# drag it across, then work out why macOS will not open it" with one line, and
# the one remaining manual step is spelled out in the cask's caveats.
#
# The cask points at the same DMG the updater downloads and carries the same
# SHA-256 the signed manifest does, so there is one artefact and one digest --
# not a second copy on another host that can drift out of step.
#
# The tap itself is a separate git repository (see packaging/homebrew/README.md).
# This script only produces the file to commit into it.

set -euo pipefail

cd "$(dirname "$0")/.."

VERSION="$(sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -1)"
DMG="target/release/LiteCap-${VERSION}.dmg"
OUT="target/release/litecap.rb"
while [[ $# -gt 0 ]]; do
    case "$1" in
        --dmg) DMG="$2"; shift 2 ;;
        --out) OUT="$2"; shift 2 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done

[[ -f "$DMG" ]] || {
    echo "no disk image at $DMG" >&2
    echo "build one with scripts/make-dmg.sh, or pass --dmg" >&2
    exit 1
}

DIGEST="$(shasum -a 256 "$DMG" | cut -d' ' -f1)"

# The version in the cask has to be the one the URL will resolve to, and the
# URL is built from the file name. A mismatch here produces a cask that
# downloads a 404 and reports it as a checksum failure.
case "$(basename "$DMG")" in
    "LiteCap-${VERSION}.dmg") ;;
    *)
        echo "ERROR: $DMG is not named LiteCap-${VERSION}.dmg" >&2
        echo "       The cask builds its download URL from the version, so the" >&2
        echo "       disk image on the server must carry that name." >&2
        exit 1
        ;;
esac

sed -e "s/@VERSION@/${VERSION}/" -e "s/@SHA256@/${DIGEST}/" \
    packaging/homebrew/litecap.rb.in > "$OUT"

# A template that still has a placeholder in it means someone renamed one.
if grep -q '@[A-Z0-9_]*@' "$OUT"; then
    echo "ERROR: unfilled placeholder left in $OUT" >&2
    grep -n '@[A-Z0-9_]*@' "$OUT" >&2
    exit 1
fi

echo "Wrote $OUT"
echo
echo "  version  ${VERSION}"
echo "  sha256   ${DIGEST}"
echo
echo "Commit it into the tap as Casks/litecap.rb, then:"
echo "  brew update && brew install --cask litecap"
