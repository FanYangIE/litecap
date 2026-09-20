#!/usr/bin/env bash
# Build LiteCap.app.
#
# macOS will not grant Screen Recording to a bare executable: the permission is
# attached to an application's identity, which means a bundle with a stable
# CFBundleIdentifier and a code signature. `cargo build` alone therefore
# produces a binary that starts, sees the menu bar, and can never capture
# anything. This script is the missing step.
#
# Usage:  scripts/make-app-bundle.sh [--sign IDENTITY]
#
# With no arguments the bundle is signed ad-hoc, which is enough for running it
# yourself. Distributing it to anyone else needs a real Developer ID identity
# and notarisation.

set -euo pipefail

cd "$(dirname "$0")/.."

# TCC keys Screen Recording off this string, and changing it after a release
# makes every existing user re-grant the permission. Pick the real one *before*
# the first public build and never move it: set LITECAP_BUNDLE_ID to your own
# reverse-DNS identifier, e.g. com.example.snap.
BUNDLE_ID="${LITECAP_BUNDLE_ID:-me.fanyang.litecap}"
# Flipped to 0 by scripts/set-bundle-id.sh. A separate flag rather than a
# comparison against the identifier itself: that script rewrites every
# occurrence of the old string, warning and all, so a literal comparison
# cheerfully starts warning about the real identifier.
BUNDLE_ID_IS_PLACEHOLDER=0

# LiteCap is a menu bar app: LSUIElement hides it from the Dock, the app switcher
# and Launchpad, which is what every menu bar utility does. Set
# LITECAP_DOCK_ICON=1 to build it as an ordinary app instead — it then shows up in
# Launchpad and the Dock, at the cost of a Dock icon that does nothing, since
# LiteCap has no main window to bring forward.
if [[ "${LITECAP_DOCK_ICON:-0}" == "1" ]]; then
    UI_ELEMENT="false"
else
    UI_ELEMENT="true"
fi
# Default signing identity, created by scripts/make-signing-identity.sh.
DEFAULT_IDENTITY="${LITECAP_SIGNING_IDENTITY:-LiteCap Local Signing}"

IDENTITY=""
while [[ $# -gt 0 ]]; do
    case "$1" in
        --sign) IDENTITY="$2"; shift 2 ;;
        --adhoc) IDENTITY="-"; shift ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done

# Prefer a real identity whenever one exists. Ad-hoc signing pins the code
# requirement to the binary's hash, so every rebuild silently revokes the
# Screen Recording permission — picking this up automatically is what stops
# that happening by accident.
if [[ -z "$IDENTITY" ]]; then
    if security find-identity -p codesigning 2>/dev/null | grep -qF "$DEFAULT_IDENTITY"; then
        IDENTITY="$DEFAULT_IDENTITY"
    else
        IDENTITY="-"
    fi
fi

VERSION="$(sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -1)"
APP="target/release/LiteCap.app"

# The SDK a binary is linked against is recorded in its LC_BUILD_VERSION, and
# LaunchServices refuses to launch an app built against an SDK newer than the
# machine it lands on: "You can't use this version of the application LiteCap
# with this version of macOS", which names neither the SDK nor the version and
# so points at everything except the cause. The command line tools install the
# next SDK months before that system ships -- MacOSX.sdk pointed at 27.0 while
# this machine ran 26.6 -- so the default SDK is not safe to build a release
# with.
#
# The ceiling is a decision about who the release is for, not a fact about this
# machine. Pinning it to *this* machine's version was the rule until 2026-09-20,
# and it holds only until the build machine takes an upgrade first: macOS 27
# arrived here, the ceiling rose with it, and the next release would have
# refused to launch for every user still on 26 -- an update that bricks the app
# for the people most likely to take it. So the ceiling is written down, and it
# moves when the *users* have moved, not when this machine has.
SDK_CEILING="${LITECAP_SDK_MAJOR:-26}"
HOST_MAJOR="$(sw_vers -productVersion | cut -d. -f1)"
# Building against an SDK newer than this machine is also refused by the linker
# in practice, so the target is the lower of the two.
if [[ "$HOST_MAJOR" -lt "$SDK_CEILING" ]]; then
    TARGET_SDK_MAJOR="$HOST_MAJOR"
else
    TARGET_SDK_MAJOR="$SDK_CEILING"
fi
if [[ -z "${SDKROOT:-}" ]]; then
    SDK_MAJOR="$(xcrun --show-sdk-version | cut -d. -f1)"
    if [[ "$SDK_MAJOR" -gt "$TARGET_SDK_MAJOR" ]]; then
        CANDIDATE="$(dirname "$(xcrun --show-sdk-path)")/MacOSX${TARGET_SDK_MAJOR}.sdk"
        if [[ -d "$CANDIDATE" ]]; then
            export SDKROOT="$CANDIDATE"
            echo "==> default SDK is ${SDK_MAJOR}, above the ${TARGET_SDK_MAJOR} ceiling; using $(basename "$SDKROOT")"
        else
            cat >&2 <<WARN
WARNING: the default SDK ($(xcrun --show-sdk-version)) is newer than macOS
         ${TARGET_SDK_MAJOR}, and no MacOSX${TARGET_SDK_MAJOR}.sdk was found beside it.
         The build will not start on any machine older than the SDK. Install
         the matching SDK, set SDKROOT by hand, or raise LITECAP_SDK_MAJOR if
         everyone the release is for is on a newer system.

WARN
        fi
    fi
fi

# Universal by default.
#
# README has promised "Apple silicon and Intel" from the start, but the build
# only ever produced whatever this machine happens to be -- an arm64-only
# binary, which an Intel Mac refuses with a LaunchServices message that reads
# the same as a version mismatch. A machine still on macOS 13 is quite likely
# to be an Intel one that cannot go any higher, so this is exactly the audience
# the fallback path was added for.
#
# Set LITECAP_ARCHS="arm64" for a quicker build while developing.
ARCHS="${LITECAP_ARCHS:-arm64 x86_64}"

rust_target() {
    case "$1" in
        arm64) echo "aarch64-apple-darwin" ;;
        x86_64) echo "x86_64-apple-darwin" ;;
        *) echo "unknown architecture: $1" >&2; exit 2 ;;
    esac
}

# The SDK recorded in a binary, which is the only account of the build that
# cannot lie. cargo does not treat SDKROOT as an input to its freshness check:
# a binary left behind by an earlier `cargo build` or `cargo test` that ran
# without it is considered up to date and reused as-is, carrying whatever SDK
# that run picked up. The export above then silently does nothing.
#
# Both spellings are needed: arm64 records this in LC_BUILD_VERSION, while
# x86_64 still uses the older LC_VERSION_MIN_MACOSX. Matching only the first
# returns an empty string for the Intel slice, and an empty string compares as
# zero in `-gt`, so the check silently passes on the architecture it was least
# able to test. Hence the emptiness check below: a gate that cannot read its
# input must fail, not wave things through.
binary_sdk() {
    otool -l "$1" | awk '
        /LC_BUILD_VERSION|LC_VERSION_MIN_MACOSX/ { f = 1 }
        f && $1 == "sdk" { print $2; exit }
    '
}

SLICES=()
for arch in $ARCHS; do
    target="$(rust_target "$arch")"
    echo "==> building release binary ($arch)"
    cargo build --release --target "$target"
    slice="target/${target}/release/litecap"
    if [[ -z "$(binary_sdk "$slice")" ]]; then
        echo "ERROR: cannot read the SDK version out of $slice." >&2
        echo "       Refusing to ship a binary whose SDK could not be checked." >&2
        exit 1
    fi
    if [[ "$(binary_sdk "$slice" | cut -d. -f1)" -gt "$TARGET_SDK_MAJOR" ]]; then
        echo "==> $arch carries SDK $(binary_sdk "$slice"); relinking"
        # Nothing else makes cargo redo the link step: every input it knows
        # about is unchanged.
        find crates -name '*.rs' -exec touch {} +
        cargo build --release --target "$target"
        if [[ "$(binary_sdk "$slice" | cut -d. -f1)" -gt "$TARGET_SDK_MAJOR" ]]; then
            echo "ERROR: $arch is still linked against SDK $(binary_sdk "$slice")," >&2
            echo "       newer than macOS ${TARGET_SDK_MAJOR}. It would not launch on" >&2
            echo "       an older system." >&2
            exit 1
        fi
    fi
    SLICES+=("$slice")
done

echo "==> assembling $APP"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
if [[ "${#SLICES[@]}" -gt 1 ]]; then
    lipo -create -output "$APP/Contents/MacOS/litecap" "${SLICES[@]}"
else
    cp "${SLICES[0]}" "$APP/Contents/MacOS/litecap"
fi
echo "    architectures: $(lipo -archs "$APP/Contents/MacOS/litecap")"

echo "==> rendering the application icon"
# Drawn from geometry at every size rather than resampled from one master, so
# the 16-point icon in the Finder list view is as clean as the 512.
ICONSET="target/release/LiteCap.iconset"
rm -rf "$ICONSET"
# Host-only on purpose: this one just draws the icon, and never ships.
cargo build --release --example make_icon >/dev/null
target/release/examples/make_icon "$ICONSET" >/dev/null
iconutil --convert icns --output "$APP/Contents/Resources/AppIcon.icns" "$ICONSET"
rm -rf "$ICONSET"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>LiteCap</string>
    <key>CFBundleDisplayName</key>
    <string>LiteCap</string>
    <key>CFBundleIdentifier</key>
    <string>${BUNDLE_ID}</string>
    <key>CFBundleExecutable</key>
    <string>litecap</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleVersion</key>
    <string>${VERSION}</string>
    <key>CFBundleShortVersionString</key>
    <string>${VERSION}</string>
    <!-- Menu bar only: no Dock tile, no app switcher entry, no Launchpad
         entry. Set LITECAP_DOCK_ICON=1 to build an ordinary app instead. -->
    <key>LSUIElement</key>
    <${UI_ELEMENT}/>
    <!-- macOS 13. Both of the Sonoma APIs LiteCap once required now have a
         runtime-checked path for Ventura: SCScreenshotManager falls back to
         CGDisplayCreateImage behind a permission gate (capture.rs), and
         -[NSApplication activate] to activateIgnoringOtherApps: (mod.rs).
         13.0 rather than lower because 13 is what has actually been tested;
         claiming a floor no one has stood on is how the message the user
         sees becomes a lie. LaunchServices refuses the app outright when this
         is above the running system, with a message naming no version. -->
    <key>LSMinimumSystemVersion</key>
    <string>13.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
</dict>
</plist>
PLIST

echo "==> signing (identity: ${IDENTITY})"
# --options runtime is the Hardened Runtime, which notarisation requires.
# It is applied to local builds too, so that anything it forbids fails here
# rather than after a release has been submitted.
#
# --timestamp needs Apple's timestamp server and only matters for a real
# identity; a locally signed build skips it so the script works offline.
TIMESTAMP="--timestamp=none"
if [[ "$IDENTITY" != "-" && "$IDENTITY" != "$DEFAULT_IDENTITY" ]]; then
    TIMESTAMP="--timestamp"
fi
# Hardened Runtime, unless LITECAP_NO_HARDENED=1 — an escape hatch for bisecting
# a permission problem against it, which has been needed once already.
HARDENED="--options runtime"
[[ "${LITECAP_NO_HARDENED:-0}" == "1" ]] && HARDENED=""
codesign --force --sign "$IDENTITY" $HARDENED $TIMESTAMP "$APP"
codesign --verify --verbose=1 "$APP"
echo "    requirement: $(codesign -d -r- "$APP" 2>&1 | sed -n 's/^designated => //p')"

cat <<DONE

Built $APP  (bundle id: ${BUNDLE_ID}, LSUIElement: ${UI_ELEMENT})

  open $APP                      run it
  $APP/Contents/MacOS/litecap --diagnose   check screens and permissions

DONE

if [[ "$BUNDLE_ID_IS_PLACEHOLDER" == "1" ]]; then
    cat <<'WARN'
NOTE: this bundle still uses a placeholder identifier.
      Run scripts/set-bundle-id.sh <your.identifier> before releasing.
      Changing it later forces every user to grant Screen Recording again.

WARN
fi

if [[ "$IDENTITY" == "-" ]]; then
    cat <<'WARN'
WARNING: signed ad-hoc, because no signing identity was found.

The code requirement is then pinned to this exact binary, so the Screen
Recording permission you grant will be revoked by the next rebuild, while
System Settings keeps showing LiteCap as enabled. Run

  scripts/make-signing-identity.sh

once, and every later build will keep the permission.
WARN
fi
