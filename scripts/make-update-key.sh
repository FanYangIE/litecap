#!/usr/bin/env bash
# Create the Ed25519 key pair that release manifests are signed with.
#
# Usage:  scripts/make-update-key.sh [path]      (default: ~/.litecap-update-key.pem)
#
# The private key never leaves your machine and is the only thing that can
# authorise an update. Anyone holding it can make every LiteCap install download
# and run whatever they like, so treat it the way you would an SSH key: back it
# up somewhere safe, and do not put it in the repository.
#
# The public key is printed as hex and gets compiled into the app, so a build
# will only accept updates signed by this exact key.

set -euo pipefail

KEY="${1:-$HOME/.litecap-update-key.pem}"

if [[ -e "$KEY" ]]; then
    echo "A key already exists at $KEY."
    echo "Delete it deliberately if you mean to rotate — every installed copy"
    echo "of LiteCap built with the old public key will stop accepting updates."
    exit 1
fi

umask 077
openssl genpkey -algorithm ed25519 -out "$KEY"
chmod 600 "$KEY"

# The last 32 bytes of the DER encoding are the raw public key.
PUBLIC="$(openssl pkey -in "$KEY" -pubout -outform DER | tail -c 32 | xxd -p -c 32)"

cat <<DONE
Private key: $KEY   (keep it; back it up; never commit it)
Public key:  $PUBLIC

Build releases with both of these set:

  export LITECAP_UPDATE_FEED=https://example.com/snap/release.txt
  export LITECAP_UPDATE_PUBLIC_KEY=$PUBLIC
  scripts/publish-release.sh

A build without them cannot check for updates at all, and says so in its menu.
DONE
