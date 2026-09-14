#!/usr/bin/env bash
# Set the application's bundle identifier, once and for all.
#
# Usage:  scripts/set-bundle-id.sh io.github.you.snap
#
# macOS attaches the Screen Recording grant to this string. Changing it after a
# release makes every existing user grant the permission again, with no
# explanation from LiteCap's side, and leaves a dead entry in their System
# Settings. So: pick it before the first public build, run this once, and never
# run it again.
#
# It writes the default into make-app-bundle.sh — rather than relying on an
# environment variable that a future build might forget — and updates the
# `tccutil` lines in the docs so the instructions match what is shipped.

set -euo pipefail
cd "$(dirname "$0")/.."

NEW="${1:-}"
if [[ -z "$NEW" ]]; then
    echo "usage: scripts/set-bundle-id.sh <identifier>" >&2
    echo "example: scripts/set-bundle-id.sh io.github.you.snap" >&2
    exit 2
fi

# Reverse-DNS shape. No DNS lookup happens — macOS only needs it to be unique
# and stable — but anything outside this character set will confuse codesign.
if ! [[ "$NEW" =~ ^[a-z0-9]([a-z0-9-]*[a-z0-9])?(\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)+$ ]]; then
    echo "Not a usable identifier: $NEW" >&2
    echo "Use lowercase letters, digits, hyphens and dots, e.g. io.github.you.snap" >&2
    exit 2
fi

CURRENT="$(sed -n 's/^BUNDLE_ID="\${LITECAP_BUNDLE_ID:-\(.*\)}"$/\1/p' scripts/make-app-bundle.sh)"
if [[ "$CURRENT" == "$NEW" ]]; then
    echo "Already $NEW; nothing to do."
    exit 0
fi

echo "==> $CURRENT  ->  $NEW"
for f in scripts/make-app-bundle.sh scripts/make-signing-identity.sh \
         README.md docs/RELEASING.md docs/FIRST-RUN-TEST.md; do
    if grep -qF "$CURRENT" "$f"; then
        sed -i '' "s/${CURRENT//./\\.}/${NEW}/g" "$f"
        echo "    updated $f"
    fi
done

# The identifier is now a real one, so stop warning about it.
if grep -q '^BUNDLE_ID_IS_PLACEHOLDER=' scripts/make-app-bundle.sh; then
    sed -i '' 's/^BUNDLE_ID_IS_PLACEHOLDER=.*/BUNDLE_ID_IS_PLACEHOLDER=0/' scripts/make-app-bundle.sh
fi

cat <<DONE

Done. Two things follow from this:

  1. Anyone who already granted Screen Recording to $CURRENT must grant it
     again, and should clear the stale entry:
         tccutil reset ScreenCapture $CURRENT

  2. Rebuild before testing anything:
         scripts/make-app-bundle.sh && scripts/make-dmg.sh

DONE
