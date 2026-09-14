#!/usr/bin/env bash
# Put a signed release on the server without ever serving a mismatched pair.
#
# A manifest and its detached signature are two files, and a client fetches
# both. Replace them one at a time over the network and there is a window --
# one scp round trip, roughly a second -- in which the new manifest is served
# with the old signature. A client checking for updates inside that window
# gets a signature failure, which is indistinguishable from tampering and is
# reported to the user as "the update failed". That happened on 0.9.3, on both
# platforms, and it looked like a release-wide breakage rather than a race.
#
# So nothing is published in place: everything is copied to a temporary name
# first, then renamed. A rename within a filesystem is atomic, and the two
# renames land microseconds apart instead of seconds.
#
# The artefact goes first and is never renamed over an existing file — a new
# release has a new file name — so a client that reads the new manifest can
# always fetch what it points at.
#
# Usage:
#   LITECAP_SSH="sshpass -e ssh -o ..." LITECAP_SCP="sshpass -e scp -o ..." \
#   scripts/upload-release.sh --host root@203.0.113.1 --platform macos
#
# Auth is the caller's business: this script only decides the order of things.

set -euo pipefail

cd "$(dirname "$0")/.."

HOST=""
PLATFORM=""
ROOT="/opt/www/litecap/updates"
while [[ $# -gt 0 ]]; do
    case "$1" in
        --host) HOST="$2"; shift 2 ;;
        --platform) PLATFORM="$2"; shift 2 ;;
        --root) ROOT="$2"; shift 2 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done
[[ -n "$HOST" ]] || { echo "--host is required" >&2; exit 2; }

SSH="${LITECAP_SSH:-ssh}"
SCP="${LITECAP_SCP:-scp}"
VERSION="$(sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -1)"

case "$PLATFORM" in
    macos)
        DIR="$ROOT/macos"
        ARTEFACTS=("target/release/LiteCap-${VERSION}.dmg")
        MANIFEST="target/release/release.txt"
        ;;
    windows)
        DIR="$ROOT/windows"
        ARTEFACTS=(
            "target/release/LiteCap-${VERSION}-x64.exe"
            "target/release/LiteCap-${VERSION}-setup.exe"
        )
        MANIFEST="target/release/release-windows.txt"
        ;;
    *) echo "--platform must be macos or windows" >&2; exit 2 ;;
esac

for f in "${ARTEFACTS[@]}" "$MANIFEST" "$MANIFEST.sig"; do
    [[ -f "$f" ]] || { echo "missing $f — run the publish script first" >&2; exit 1; }
done

echo "==> $PLATFORM $VERSION -> $HOST:$DIR"

# 1. The artefacts. New names, so nothing in flight is replaced.
for f in "${ARTEFACTS[@]}"; do
    echo "    $(basename "$f")"
    $SCP "$f" "$HOST:$DIR/"
done

# 2. The manifest and its signature, staged under names nothing fetches.
echo "    release.txt + .sig (staged)"
$SCP "$MANIFEST" "$HOST:$DIR/.release.txt.incoming"
$SCP "$MANIFEST.sig" "$HOST:$DIR/.release.txt.sig.incoming"

# 3. Both into place, back to back, and fix ownership while we are here.
echo "==> swapping both in"
$SSH "$HOST" "set -e
    cd '$DIR'
    mv -f .release.txt.sig.incoming release.txt.sig
    mv -f .release.txt.incoming release.txt
    chown www:www release.txt release.txt.sig $(printf '%s ' "${ARTEFACTS[@]##*/}")
    chmod 644 release.txt release.txt.sig $(printf '%s ' "${ARTEFACTS[@]##*/}")"

# 4. Read it all back and check it is what was signed. An upload that arrives
#    corrupted is worth catching here rather than on a user's machine.
echo "==> verifying what the server now serves"
BASE="https://litecap.app/updates/$PLATFORM"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
for pair in "release.txt:$MANIFEST" "release.txt.sig:$MANIFEST.sig"; do
    remote="${pair%%:*}"; local="${pair#*:}"
    curl -fsS --max-time 60 "$BASE/$remote" -o "$tmp/$remote"
    cmp -s "$tmp/$remote" "$local" || { echo "ERROR: $remote differs from what was signed" >&2; exit 1; }
    echo "    $remote matches"
done
for f in "${ARTEFACTS[@]}"; do
    name="$(basename "$f")"
    curl -fsS --max-time 300 "$BASE/$name" -o "$tmp/$name"
    cmp -s "$tmp/$name" "$f" || { echo "ERROR: $name differs from what was built" >&2; exit 1; }
    echo "    $name matches"
done

echo
echo "Published $PLATFORM $VERSION."
