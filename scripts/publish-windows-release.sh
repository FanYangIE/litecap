#!/usr/bin/env bash
# Build a Windows release and the signed manifest that tells installed copies
# about it. The counterpart of publish-release.sh, which does the same for the
# disk image.
#
#   export LITECAP_UPDATE_FEED=https://litecap.app/updates/windows/release.txt
#   export LITECAP_UPDATE_PUBLIC_KEY=<hex from make-update-key.sh>
#   scripts/publish-windows-release.sh [--key ~/.litecap-update-key.pem] [--notes "..."]
#
# A manifest carries one url, so each platform has its own feed. The same key
# signs both: it authorises releases, not platforms.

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
EXE="target/release/LiteCap-${VERSION}-x64.exe"
MANIFEST="target/release/release-windows.txt"

echo "==> building ${VERSION} with the update feed baked in"
# make-windows-exe.sh touches update.rs and verifies the feed reached the
# binary; both matter here, because a release that cannot check for updates is
# a release nobody can be moved off.
scripts/make-windows-exe.sh

# The installer is built here, from the executable that was just verified, so
# the setup the website hands out and the executable the updater fetches can
# never be two different builds. They were, briefly, and it is exactly the kind
# of mismatch nobody notices until an update refuses to apply.
echo "==> wrapping it in the installer"
scripts/make-windows-installer.sh

SETUP="target/release/LiteCap-${VERSION}-setup.exe"
[[ -f "$SETUP" ]] || { echo "ERROR: $SETUP was not produced." >&2; exit 1; }

DIGEST="$(shasum -a 256 "$EXE" | cut -d' ' -f1)"
DOWNLOAD="${LITECAP_UPDATE_DOWNLOAD:-$(dirname "$LITECAP_UPDATE_FEED")/LiteCap-${VERSION}-x64.exe}"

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

Built and signed ${VERSION} for Windows.

  $EXE             the executable the updater swaps in
  $SETUP    the installer the website hands out
  $MANIFEST        ->  $LITECAP_UPDATE_FEED
  $MANIFEST.sig    ->  ${LITECAP_UPDATE_FEED}.sig

The download URL in the manifest is
  $DOWNLOAD
DONE
