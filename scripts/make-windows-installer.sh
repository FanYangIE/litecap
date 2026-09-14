#!/usr/bin/env bash
# Wrap the Windows build in a per-user installer.
#
# A bare .exe is not a way to ship a tray tool: it runs from wherever it was
# downloaded, so tidying the Downloads folder uninstalls it by accident, and
# there is no Start Menu entry, no entry in Settings > Apps, and nothing to
# uninstall. This produces one.
#
# Per-user, into %LOCALAPPDATA%\Programs\LiteCap -- see the note at the top of
# packaging/windows/litecap.nsi for why that is not negotiable.
#
#   brew install makensis
#
# Usage:  scripts/make-windows-installer.sh
#         (builds the exe first if it is not already there)

set -euo pipefail

cd "$(dirname "$0")/.."

command -v makensis >/dev/null || {
    echo "ERROR: makensis not found. brew install makensis" >&2
    exit 1
}

VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
EXE="target/release/LiteCap-${VERSION}-x64.exe"
ICON="crates/litecap-app/litecap.ico"
OUT="target/release/LiteCap-${VERSION}-setup.exe"

if [[ ! -f "$EXE" ]]; then
    echo "==> $EXE not found; building it"
    scripts/make-windows-exe.sh
fi

[[ -f "$ICON" ]] || {
    echo "ERROR: $ICON missing. Run scripts/make-windows-exe.sh first." >&2
    exit 1
}

echo "==> building the installer"
LOG="$(mktemp)"
trap 'rm -f "$LOG"' EXIT
makensis -V3 \
    "-DVERSION=$VERSION" \
    "-DSOURCE_EXE=$PWD/$EXE" \
    "-DICON=$PWD/$ICON" \
    "-DOUTFILE=$PWD/$OUT" \
    packaging/windows/litecap.nsi | tee "$LOG"

[[ -f "$OUT" ]] || { echo "ERROR: makensis produced no output." >&2; exit 1; }

# The payload has to actually be in there. A script whose `File` line silently
# matched nothing still produces a working-looking installer that unpacks an
# empty directory, and that only shows up on a user's machine. The payload is
# LZMA'd, so it cannot be grepped for: check the size makensis reports for the
# install data against the executable that went in.
PACKED="$(sed -n 's/^Install data:.*(\([0-9]*\) bytes)/\1/p' "$LOG" | tail -1)"
EXE_BYTES="$(wc -c < "$EXE" | tr -d ' ')"
if [[ -z "$PACKED" || "$PACKED" -lt "$EXE_BYTES" ]]; then
    echo "ERROR: $OUT carries ${PACKED:-0} bytes of data but $EXE is $EXE_BYTES." >&2
    echo "       The executable did not make it into the installer." >&2
    exit 1
fi
echo "==> payload verified: $PACKED bytes of install data"

echo
echo "Built $OUT ($(du -h "$OUT" | cut -f1))"
echo
echo "Installs to %LOCALAPPDATA%\\Programs\\LiteCap for the current user:"
echo "no UAC prompt, and the self-updater can still replace the executable."
echo
echo "Unsigned: SmartScreen warns on first run (More info -> Run anyway)."
