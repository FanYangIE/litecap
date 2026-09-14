#!/usr/bin/env bash
# Create a stable, self-signed code-signing identity, so macOS stops asking for
# Screen Recording every time LiteCap is rebuilt.
#
# Usage:  scripts/make-signing-identity.sh ["Identity Name"]
#         scripts/make-dmg.sh --sign "Identity Name"
#
# Why this exists
# ---------------
# `codesign -s -` signs ad-hoc: there is no identity, so the code requirement
# macOS stores alongside a granted permission ends up pinned to the binary's
# hash. Rebuild the app and the hash changes, the stored requirement no longer
# matches, and TCC asks again — while still showing LiteCap as enabled in System
# Settings, which is what makes it so confusing.
#
# Signing with a certificate instead pins the requirement to the *certificate*,
# which does not change when the code does. One grant then survives every
# rebuild.
#
# This is for your own machines. Distributing to other people still needs a
# real Apple Developer ID and notarisation; a self-signed certificate is not
# trusted anywhere but here.
#
# No password and no sudo: the certificate does not need to be *trusted* to be
# used for signing, and TCC keys off the certificate either way. `security
# find-identity` will list it as CSSMERR_TP_NOT_TRUSTED, which is expected and
# harmless here — it only means Gatekeeper would not accept the app from the
# internet, which was already true of an ad-hoc signature.

set -euo pipefail

NAME="${1:-LiteCap Local Signing}"

if security find-identity -p codesigning | grep -qF "$NAME"; then
    echo "The identity \"$NAME\" already exists."
    echo "Build with:  scripts/make-dmg.sh --sign \"$NAME\""
    exit 0
fi

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

echo "==> generating a self-signed code-signing certificate"
openssl req -x509 -newkey rsa:2048 -nodes -days 3650 \
    -keyout "$WORK/key.pem" -out "$WORK/cert.pem" \
    -subj "/CN=$NAME" \
    -addext "basicConstraints=critical,CA:false" \
    -addext "keyUsage=critical,digitalSignature" \
    -addext "extendedKeyUsage=critical,codeSigning" \
    2>/dev/null

# Legacy PBE on purpose: OpenSSL 3 defaults to AES-256 with a SHA-256 MAC,
# which the Security framework's PKCS#12 reader rejects with a misleading
# "wrong password" error.
IMPORT_PASSWORD="snap-import-$$"
openssl pkcs12 -export -inkey "$WORK/key.pem" -in "$WORK/cert.pem" \
    -out "$WORK/identity.p12" -passout "pass:$IMPORT_PASSWORD" \
    -keypbe PBE-SHA1-3DES -certpbe PBE-SHA1-3DES -macalg sha1 2>/dev/null

echo "==> importing it into your login keychain"
# -A lets codesign use the key without a keychain prompt on every build.
security import "$WORK/identity.p12" \
    -k "$HOME/Library/Keychains/login.keychain-db" \
    -P "$IMPORT_PASSWORD" -T /usr/bin/codesign -A >/dev/null

echo
if security find-identity -p codesigning | grep -qF "$NAME"; then
    cat <<DONE
Created the identity "$NAME".

The build scripts pick it up automatically from now on. Rebuild and reinstall
once:

  scripts/make-dmg.sh
  open target/release/LiteCap-*.dmg          # drag LiteCap onto Applications

Then grant Screen Recording one last time. From here on, rebuilding LiteCap will
not invalidate that grant.

If you already granted the permission to an earlier build, clear the stale
record first so the next prompt starts clean:

  tccutil reset ScreenCapture me.fanyang.litecap
DONE
else
    echo "The identity was not created. Nothing has been changed permanently"
    echo "except possibly a certificate in your login keychain, which you can"
    echo "remove in Keychain Access by searching for \"$NAME\"."
    exit 1
fi
