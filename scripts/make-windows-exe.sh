#!/usr/bin/env bash
# Build litecap.exe for Windows, icon and all.
#
# Cross-compiles from macOS through mingw-w64. The icon has to be generated
# before cargo runs, because build.rs reads it off disk: rendering it from
# `litecap_core::icon` inside build.rs would mean the crate depending on itself.
#
#   brew install mingw-w64
#   rustup target add x86_64-pc-windows-gnu
#
# Usage:  scripts/make-windows-exe.sh

set -euo pipefail

cd "$(dirname "$0")/.."

TARGET="${LITECAP_WINDOWS_TARGET:-x86_64-pc-windows-gnu}"
ICON="crates/litecap-app/litecap.ico"

echo "==> rendering the application icon"
# Drawn from geometry at every size rather than resampled from one master, so
# the 16px icon in Explorer's list view is as clean as the 256.
cargo run --release --quiet --example make_ico -- "$ICON"

# `option_env!` is read when the crate compiles, and Cargo only reruns a build
# on an env change it was told to watch -- which it learns from the *previous*
# run of build.rs. Right after that list changes, one build still comes out
# stale. Touching the file that reads the variables removes the ambiguity for
# the price of recompiling three small crates.
if [[ -n "${LITECAP_UPDATE_FEED:-}" || -n "${LITECAP_UPDATE_PUBLIC_KEY:-}" ]]; then
    touch crates/litecap-core/src/update.rs
fi

# Lint the Windows target before building it. The host's `cargo clippy` never
# compiles this backend at all, so a mistake in the window procedure reaches a
# release with nothing having looked at it -- which is exactly how 0.9.6 went
# out with an unimported `WM_SETCURSOR` acting as a catch-all pattern that
# swallowed every mouse message after it.
echo "==> linting $TARGET"
if ! cargo clippy --release --target "$TARGET" --workspace 2>&1 | tee /tmp/litecap-clippy.$$ >/dev/null; then
    cat /tmp/litecap-clippy.$$ >&2
    rm -f /tmp/litecap-clippy.$$
    echo "ERROR: clippy failed for $TARGET." >&2
    exit 1
fi
# Unreachable arms and unused imports in a wndproc are silent at run time and
# fatal in behaviour; they are not allowed through even as warnings.
if grep -qE 'unreachable pattern|unused import' /tmp/litecap-clippy.$$; then
    grep -B2 -A6 -E 'unreachable pattern|unused import' /tmp/litecap-clippy.$$ >&2
    rm -f /tmp/litecap-clippy.$$
    echo "ERROR: the $TARGET build has unreachable match arms or unused imports." >&2
    exit 1
fi
rm -f /tmp/litecap-clippy.$$

echo "==> building for $TARGET"
cargo build --release --target "$TARGET"

EXE="target/${TARGET}/release/litecap.exe"
VERSION="$(sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -1)"
OUT="target/release/LiteCap-${VERSION}-x64.exe"
cp "$EXE" "$OUT"

# Verify the resources actually landed. windres failing is a warning, not an
# error, so without this check a build silently ships the blank-page icon.
if ! "${TARGET/x86_64-pc-windows-gnu/x86_64-w64-mingw32}-objdump" -h "$OUT" | grep -q '\.rsrc'; then
    echo "ERROR: $OUT has no .rsrc section — the icon was not embedded." >&2
    exit 1
fi

# If a feed was asked for, prove it is in the binary. `option_env!` reads at
# compile time, so a stale cached library produces a build whose update menu
# says "this build has no update feed" -- indistinguishable from not having
# configured one, and the script would otherwise report success.
if [[ -n "${LITECAP_UPDATE_FEED:-}" ]]; then
    # `grep -q` exits on the first match, which under `pipefail` makes the
    # whole pipeline fail on SIGPIPE -- "found it" reads as "did not".
    if [[ "$(strings -a "$OUT" | grep -cF "$LITECAP_UPDATE_FEED" || true)" -eq 0 ]]; then
        echo "ERROR: LITECAP_UPDATE_FEED is set but is not in $OUT." >&2
        echo "       The update feed did not make it into the build." >&2
        exit 1
    fi
    echo "==> update feed embedded: $LITECAP_UPDATE_FEED"
fi

echo
echo "Built $OUT ($(du -h "$OUT" | cut -f1))"
echo
echo "Unsigned: Windows shows a SmartScreen warning on first run"
echo "(More info -> Run anyway). A code-signing certificate is the only fix."
