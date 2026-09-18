# The Homebrew tap

`brew install --cask litecap` is the shortest honest answer to "how do I
install this", and while the app is unsigned it is worth more than usual: it
replaces a DMG download, a drag, and a confusing refusal from Gatekeeper with
one line and one documented click.

The cask lives in a **separate git repository** from this one, because that is
how Homebrew finds it: a tap is a repo named `homebrew-<something>`, and the
cask sits at `Casks/litecap.rb` inside it.

## Creating the tap, once

```sh
gh repo create <account>/homebrew-tap --public \
    --description "Homebrew tap for LiteCap"
git clone https://github.com/<account>/homebrew-tap
mkdir -p homebrew-tap/Casks
```

Users then install with:

```sh
brew tap <account>/tap
brew install --cask litecap
```

`brew tap <account>/tap` expands to `github.com/<account>/homebrew-tap`, which
is why the repository has to carry the `homebrew-` prefix and the tap name
does not.

## Publishing a release into it

`scripts/make-homebrew-cask.sh` writes `target/release/litecap.rb` from
`litecap.rb.in`, filling in the version from `Cargo.toml` and the SHA-256 of
the disk image that was actually built. Run it **after** the DMG is uploaded,
copy the result into the tap, and commit:

```sh
scripts/make-homebrew-cask.sh
cp target/release/litecap.rb ../homebrew-tap/Casks/litecap.rb
cd ../homebrew-tap && git commit -am "litecap 0.9.x" && git push
```

The digest is the one Homebrew will check the download against, so the disk
image has to be on the server before anyone runs `brew install`. Publishing
the cask first means a window in which the cask points at a 404 — which
Homebrew reports as a checksum failure, not a missing file.

## Checking it before pushing

```sh
brew audit --cask <account>/tap/litecap
brew install --cask <account>/tap/litecap   # on a machine that does not have it
```

`brew audit` needs a working Homebrew gem environment. On a machine where it
fails to start at all — a `json` extension error before it reads the cask —
that is Homebrew's own installation, not the cask; `ruby -c` on the file still
catches syntax errors.

## What the cask deliberately does not do

* **It does not strip the quarantine attribute.** A `postflight` running
  `xattr -dr com.apple.quarantine` would make the install seamless, and it
  would also be a tool the user trusts silently disabling the check that is
  there to protect them. The caveats explain the one-off "Open Anyway" instead.
  When LiteCap is signed and notarised, the caveats come out and nothing else
  changes.
* **It does not manage upgrades** (`auto_updates true`). LiteCap replaces its
  own copy when the user asks it to check for updates, and two updaters
  disagreeing about which version is installed is worse than one.
