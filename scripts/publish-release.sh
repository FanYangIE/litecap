#!/usr/bin/env bash
# Build a release and the signed manifest that tells installed copies about it.
#
# Usage:
#   export LITECAP_UPDATE_FEED=https://example.com/snap/release.txt
#   export LITECAP_UPDATE_PUBLIC_KEY=<hex from make-update-key.sh>
#   scripts/publish-release.sh [--key ~/.litecap-update-key.pem] [--notes "..."]
#
# Produces three files in target/release:
#
#   LiteCap-<version>.dmg    the release itself
#   release.txt           the manifest, to publish at $LITECAP_UPDATE_FEED
#   release.txt.sig       its detached signature, at $LITECAP_UPDATE_FEED.sig
#
# Upload all three. Installed copies fetch the manifest and the signature,
# check the signature against the public key compiled into them, and only then
# believe a word of it.

set -euo pipefail

cd "$(dirname "$0")/.."

KEY="$HOME/.litecap-update-key.pem"
NOTES=""
while [[ $# -gt 0 ]]; do
    case "$1" in
        --key) KEY="$2"; shift 2 ;;
        --notes) NOTES="$2"; shift 2 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done

: "${LITECAP_UPDATE_FEED:?set LITECAP_UPDATE_FEED to the URL the manifest will live at}"
: "${LITECAP_UPDATE_PUBLIC_KEY:?set LITECAP_UPDATE_PUBLIC_KEY to the hex public key}"
[[ -f "$KEY" ]] || { echo "no signing key at $KEY; run scripts/make-update-key.sh" >&2; exit 1; }

VERSION="$(sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -1)"
DMG="target/release/LiteCap-${VERSION}.dmg"
MANIFEST="target/release/release.txt"

echo "==> building ${VERSION} with the update feed baked in"
# See the note in make-windows-exe.sh: a change to the watched-variable list
# leaves exactly one stale build behind, and for an updater that build is one
# that cannot update.
touch crates/litecap-core/src/update.rs
scripts/make-dmg.sh

# Same check the Windows script makes, and for the same reason: `option_env!`
# is read at compile time, and a cached library silently produces a release
# that cannot check for updates at all.
# `grep -q` exits on the first match, which under `pipefail` makes the whole
# pipeline fail on SIGPIPE -- "found it" would read as "did not".
FEED_HITS="$(strings -a "$(dirname "$DMG")/LiteCap.app/Contents/MacOS/litecap" 2>/dev/null | grep -cF "$LITECAP_UPDATE_FEED" || true)"
if [[ "$FEED_HITS" -eq 0 ]]; then
    echo "ERROR: the feed URL is not in the built binary." >&2
    echo "       LITECAP_UPDATE_FEED was set, but the build did not pick it up." >&2
    exit 1
fi

DIGEST="$(shasum -a 256 "$DMG" | cut -d' ' -f1)"
# Where the disk image itself will sit: beside the manifest, by default.
DOWNLOAD="${LITECAP_UPDATE_DOWNLOAD:-$(dirname "$LITECAP_UPDATE_FEED")/LiteCap-${VERSION}.dmg}"

cat > "$MANIFEST" <<MANIFEST_BODY
# LiteCap release manifest. Signed; do not edit after signing.
version = ${VERSION}
url = ${DOWNLOAD}
sha256 = ${DIGEST}
notes = ${NOTES}
MANIFEST_BODY

echo "==> signing the manifest"
openssl pkeyutl -sign -inkey "$KEY" -rawin -in "$MANIFEST" -out "$MANIFEST.raw"
xxd -p -c 64 "$MANIFEST.raw" | tr -d '\n' > "$MANIFEST.sig"
rm -f "$MANIFEST.raw"

cat <<DONE

Built and signed ${VERSION}.

  $DMG
  $MANIFEST        ->  $LITECAP_UPDATE_FEED
  $MANIFEST.sig    ->  ${LITECAP_UPDATE_FEED}.sig

The download URL in the manifest is
  $DOWNLOAD
Set LITECAP_UPDATE_DOWNLOAD before running this if that is not where you will put
the disk image.
DONE
