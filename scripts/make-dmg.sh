#!/usr/bin/env bash
# Build LiteCap.dmg — the "drag it to Applications" disk image, laid out the way
# a macOS installer is expected to look: a sized window in icon view, the app
# on the left, an Applications alias on the right, an arrow between them.
#
# Usage:  scripts/make-dmg.sh [--sign IDENTITY] [--plain]
#
#   --sign   sign the app and the image with a Developer ID identity
#   --plain  skip the Finder layout pass (see below)
#
# The layout is applied by telling Finder where to put things, because that is
# the only way to write the `.DS_Store` that carries a window's size, view mode,
# icon positions and background. Finder is scripted through AppleScript, which
# means the terminal running this script needs permission to control Finder —
# macOS asks once, the first time. If that is refused, or the script runs
# somewhere without a Finder (CI), the layout pass is skipped and the image
# still works; it just opens as a plain list.

set -euo pipefail

cd "$(dirname "$0")/.."

# Mirrors make-app-bundle.sh: an explicit --sign wins, otherwise the local
# signing identity if it exists, otherwise ad-hoc. Without this the script
# would print the ad-hoc warning even when the bundle it just built was
# properly signed.
DEFAULT_IDENTITY="${LITECAP_SIGNING_IDENTITY:-LiteCap Local Signing}"
SIGN_ARGS=()
IDENTITY=""
PLAIN=0
while [[ $# -gt 0 ]]; do
    case "$1" in
        --sign) IDENTITY="$2"; SIGN_ARGS=(--sign "$2"); shift 2 ;;
        --plain) PLAIN=1; shift ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done

if [[ -z "$IDENTITY" ]]; then
    if security find-identity -p codesigning 2>/dev/null | grep -qF "$DEFAULT_IDENTITY"; then
        IDENTITY="$DEFAULT_IDENTITY"
    else
        IDENTITY="-"
    fi
fi

VERSION="$(sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -1)"
APP="target/release/LiteCap.app"
DMG="target/release/LiteCap-${VERSION}.dmg"
VOLUME="LiteCap ${VERSION}"

# Window geometry, in points. The background is drawn to match.
WIN_W=560
WIN_H=380
ICON_SIZE=128
APP_X=150
APP_Y=190
DEST_X=410
DEST_Y=190

# The odd expansion keeps `set -u` happy with an empty array on bash 3.2,
# which is still what /bin/bash is on macOS.
"$(dirname "$0")/make-app-bundle.sh" ${SIGN_ARGS[@]+"${SIGN_ARGS[@]}"}

echo "==> staging disk image contents"
STAGE="$(mktemp -d)"
MOUNT=""
cleanup() {
    [[ -n "$MOUNT" ]] && hdiutil detach "$MOUNT" -quiet -force 2>/dev/null || true
    rm -rf "$STAGE"
}
trap cleanup EXIT

# ditto rather than cp: it is the only copy that reliably preserves the
# extended attributes and signature of an application bundle.
ditto "$APP" "$STAGE/LiteCap.app"
ln -s /Applications "$STAGE/Applications"

if [[ "$PLAIN" -eq 0 ]]; then
    echo "==> drawing the window background"
    mkdir -p "$STAGE/.background"
    python3 scripts/dmg_background.py \
        "$WIN_W" "$WIN_H" "$APP_X" "$APP_Y" "$DEST_X" "$DEST_Y" \
        "$STAGE/.background/background.png" "$STAGE/.background/background@2x.png"
    # A two-representation TIFF is how a Finder background stays sharp on a
    # Retina display; tiffutil ships with macOS.
    tiffutil -cathidpicheck \
        "$STAGE/.background/background.png" \
        "$STAGE/.background/background@2x.png" \
        -out "$STAGE/.background/background.tiff" >/dev/null 2>&1 || true
    rm -f "$STAGE/.background/background.png" "$STAGE/.background/background@2x.png"
fi

echo "==> building a writable image"
rm -f "$DMG" "$DMG.rw.dmg"
# Room for the staged contents plus Finder's own metadata.
hdiutil create -srcfolder "$STAGE" -volname "$VOLUME" -fs HFS+ \
    -format UDRW -quiet "$DMG.rw.dmg"

if [[ "$PLAIN" -eq 0 ]]; then
    echo "==> arranging the window"
    MOUNT="/Volumes/$VOLUME"
    hdiutil attach "$DMG.rw.dmg" -noautoopen -quiet
    # Finder needs a moment after the mount before it will answer.
    sleep 2

    if osascript - "$VOLUME" "$WIN_W" "$WIN_H" "$ICON_SIZE" \
                   "$APP_X" "$APP_Y" "$DEST_X" "$DEST_Y" <<'APPLESCRIPT' >/dev/null 2>&1
on run argv
    set volumeName to item 1 of argv
    set winW to (item 2 of argv) as integer
    set winH to (item 3 of argv) as integer
    set iconSize to (item 4 of argv) as integer
    set appX to (item 5 of argv) as integer
    set appY to (item 6 of argv) as integer
    set destX to (item 7 of argv) as integer
    set destY to (item 8 of argv) as integer

    tell application "Finder"
        tell disk volumeName
            open
            set current view of container window to icon view
            set toolbar visible of container window to false
            set statusbar visible of container window to false
            set the bounds of container window to {200, 120, 200 + winW, 120 + winH}
            set opts to the icon view options of container window
            set arrangement of opts to not arranged
            set icon size of opts to iconSize
            set text size of opts to 13
            try
                set background picture of opts to file ".background:background.tiff"
            end try
            set position of item "LiteCap.app" of container window to {appX, appY}
            set position of item "Applications" of container window to {destX, destY}
            update without registering applications
            delay 1
            close
        end tell
    end tell
end run
APPLESCRIPT
    then
        echo "    layout applied"
    else
        echo "    NOTE: Finder would not take the layout (no permission to control"
        echo "          Finder, or no Finder here). The image still works; it will"
        echo "          just open as a plain window. Grant the terminal access under"
        echo "          System Settings > Privacy & Security > Automation, or pass"
        echo "          --plain to skip this step."
    fi

    # Mounting read-write leaves the system's own bookkeeping behind; none of
    # it belongs in a shipped image.
    rm -rf "$MOUNT/.fseventsd" "$MOUNT/.Trashes" "$MOUNT/.TemporaryItems"
    sync
    hdiutil detach "$MOUNT" -quiet
    MOUNT=""
fi

echo "==> compressing"
hdiutil convert "$DMG.rw.dmg" -format UDZO -imagekey zlib-level=9 -quiet -o "$DMG"
rm -f "$DMG.rw.dmg"

# Signing the image is separate from signing the app inside it, and until
# there is a Developer ID it may be actively harmful: Gatekeeper treats "signed
# by someone I cannot verify" more harshly than "not signed at all", so a
# locally signed image can cost the user a trip to System Settings that an
# unsigned one would not. Set LITECAP_SIGN_DMG=0 to compare the two on a real
# machine -- the app inside stays signed either way, which is what the Screen
# Recording grant depends on.
if [[ "$IDENTITY" != "-" && "${LITECAP_SIGN_DMG:-1}" != "0" ]]; then
    echo "==> signing the disk image"
    codesign --force --sign "$IDENTITY" --timestamp "$DMG"
else
    echo "==> leaving the disk image unsigned (LITECAP_SIGN_DMG=0)"
fi

SIZE="$(du -h "$DMG" | cut -f1)"
echo
echo "Built $DMG ($SIZE)"
echo
echo "To install:  open \"$DMG\"  and drag LiteCap onto Applications."
echo
echo "LiteCap lives in the menu bar. It has no Dock icon and does not appear in"
echo "Launchpad -- that is what LSUIElement means, and it is what every menu bar"
echo "app does. Find it with Spotlight or in the Applications folder."
echo
echo "First launch asks for Screen Recording. After granting it, relaunch LiteCap:"
echo "macOS decides at launch whether an app may record the screen."

if [[ "$IDENTITY" == "-" ]]; then
    cat <<'NOTE'

This image is signed ad-hoc: fine for installing on machines you control, but
Gatekeeper will refuse it if it is downloaded from the internet, because the
quarantine flag plus an ad-hoc signature is a rejection. To hand it to other
people, sign and notarise instead:

  scripts/make-dmg.sh --sign "Developer ID Application: YOUR NAME (TEAMID)"
  xcrun notarytool submit target/release/LiteCap-*.dmg \
      --apple-id you@example.com --team-id TEAMID --password APP_SPECIFIC_PW \
      --wait
  xcrun stapler staple target/release/LiteCap-*.dmg

Also change CFBundleIdentifier before distributing: see LITECAP_BUNDLE_ID in
scripts/make-app-bundle.sh.
NOTE
fi
