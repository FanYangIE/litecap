# Releasing LiteCap for macOS

Everything in this file is about getting LiteCap onto other people's machines
without them having to fight their own operating system. The code is ready; the
distribution is not, and the gap is administrative rather than technical.

## The blocker: Gatekeeper

A build signed the way development builds are signed is **rejected**:

```
$ spctl -a -vvv -t exec LiteCap.app
LiteCap.app: rejected
origin=LiteCap Local Signing
```

Anyone who downloads that gets *"Apple could not verify LiteCap is free of
malware."* On macOS 15 the old escape hatch — right-click → Open — no longer
works; the user has to go to System Settings › Privacy & Security and press
"Open Anyway", and almost nobody does. Publishing an app in this state is
publishing an app that most people cannot run.

Fixing it needs three things, and the first is a purchase:

1. **Apple Developer Program membership** — $99/year, and the only way to get
   the certificate below.
2. **A "Developer ID Application" certificate**, created in the developer
   portal and installed in the login keychain.
3. **Notarisation**: Apple scans the upload and issues a ticket, which is
   stapled into the disk image so Gatekeeper can verify it offline.

### The procedure

```sh
# One-time: store an app-specific password for notarytool.
xcrun notarytool store-credentials litecap-notary \
    --apple-id you@example.com --team-id ABCDE12345

# Every release:
export LITECAP_BUNDLE_ID=com.example.snap          # your identifier, see below
scripts/make-app-bundle.sh --sign "Developer ID Application: Your Name (ABCDE12345)"
scripts/make-dmg.sh

xcrun notarytool submit target/release/LiteCap-*.dmg --keychain-profile litecap-notary --wait
xcrun stapler staple target/release/LiteCap-*.dmg

# The check that matters — it must say "accepted", from a clean machine.
spctl -a -vvv -t open --context context:primary-signature target/release/LiteCap-*.dmg
```

The build script already applies the **Hardened Runtime** (`--options runtime`),
which notarisation requires. LiteCap needs no entitlements: Screen Recording is a
TCC permission rather than an entitlement, and the app is not sandboxed.

## Decide the bundle identifier first, and never move it

It is `me.fanyang.litecap` today, and the build script warns about it. This
string is what macOS attaches the Screen Recording grant to. **Changing it
after a release makes every existing user grant the permission again**, with no
explanation from LiteCap's side, and their old grant lingers in System Settings
as a dead entry. Choose the real one before the first public build:

```sh
export LITECAP_BUNDLE_ID=com.yourdomain.snap
```

## Decide whether the first release can update itself

`LITECAP_UPDATE_FEED` and `LITECAP_UPDATE_PUBLIC_KEY` are compiled in. With neither
set — which is the case today — the menu item explains that the build has no
update feed, and that is a legitimate thing to ship. But it means version 0.1.0
can never tell anyone that 0.2.0 exists, and the people who install it are the
ones least likely to come looking.

### What the server has to do: nothing

It serves three static files over HTTPS. No backend, no database, no logic —
any web server, object store or static host will do.

A manifest carries exactly one `url`, so it describes exactly one platform.
Each platform therefore has its own feed, and the URL each one asks is compiled
into its own binaries:

```
https://litecap.app/updates/macos/release.txt         the macOS manifest
https://litecap.app/updates/macos/release.txt.sig     its detached signature
https://litecap.app/updates/macos/LiteCap-0.9.0.dmg   the macOS release

https://litecap.app/updates/windows/release.txt       the Windows manifest
https://litecap.app/updates/windows/release.txt.sig
https://litecap.app/updates/windows/LiteCap-0.9.0-x64.exe
```

The same signing key signs both: the key authorises *releases*, not platforms.

**The DNS record must not be proxied.** `litecap.app` is on Cloudflare, and an
orange-cloud record puts a CDN between the manifest and the app. The signature
covers the exact bytes; anything that compresses, caches or rewrites them makes
every installed copy refuse the update and report only "bad signature". Keep it
grey-cloud (DNS only).

`release.txt` is plain text, and its contents are produced for you:

```
version = 0.9.0
url = https://litecap.app/updates/macos/LiteCap-0.9.0.dmg
sha256 = <64 hex characters>
notes = What changed in this release.
```

Two requirements, both enforced by the app rather than by the server:

* **`url` must be `https://`.** A manifest pointing anywhere else is refused as
  malformed, so the download cannot be downgraded to plain HTTP.
* **The files must be served as-is.** Anything that rewrites or re-encodes the
  manifest — an HTML error page, a CDN that injects a banner, a host that
  "helpfully" appends a newline to text files — breaks the signature, and LiteCap
  will refuse the update rather than guess. Test with `curl` and compare bytes.

### Two ways this silently ships a build that cannot update

Both were real, and both were found by testing rather than by reading:

* **The variable names.** `src/update.rs` read `SNAP_UPDATE_FEED` long after
  the rename, while every script set `LITECAP_UPDATE_FEED`. The menu then says
  "this build has no update feed", which reads as *not configured* rather than
  *configured wrong*. Fixed, and both publish scripts now **verify the feed URL
  is actually in the binary** and fail if it is not.
* **One stale build after changing `build.rs`.** Cargo learns which environment
  variables to watch from the *previous* run of the build script, so the first
  build after that list changes can still come from cache. The scripts touch
  `crates/litecap-core/src/update.rs` when a feed is set, which costs three
  small recompiles and removes the ambiguity.

### Setting it up

```sh
scripts/make-update-key.sh                 # once, ever
# prints the public key as hex; keep the private key safe and off this machine

export LITECAP_UPDATE_FEED=https://litecap.app/updates/macos/release.txt
export LITECAP_UPDATE_PUBLIC_KEY=<the hex it printed>
scripts/publish-release.sh --notes "First public release."
# upload the three files it leaves in target/release/
```

Both variables are read at **compile time**, so the URL and the key are baked
into the binary: a config file an attacker can edit cannot redirect updates.
That also means the first build you publish decides the feed URL for every copy
of it — if you move the server later, the copies already out there keep asking
the old address.

**Keep the private key off this machine and out of the repository.** Whoever
holds it can make every installed copy of LiteCap download and run whatever they
like; it is the single most dangerous object in the project.

## Before you upload

- [ ] `LITECAP_BUNDLE_ID` set to the real identifier
- [ ] Signed with a Developer ID identity, notarised, stapled
- [ ] `lipo -archs` on the bundled binary lists **both** `x86_64` and `arm64`.
      The build produced whatever this machine is until 2026-09-11, while the
      README had promised both since the beginning; an Intel Mac rejects an
      arm64-only app with a message indistinguishable from a version mismatch.
- [ ] `otool -l .../MacOS/litecap | grep -A4 LC_BUILD_VERSION` shows an `sdk`
      **no newer than the oldest macOS you intend to support**. The command
      line tools ship the next SDK months early, and an app linked against a
      newer SDK than the machine it lands on is refused by LaunchServices with
      "You can't use this version of the application LiteCap with this version
      of macOS".

      The ceiling is `LITECAP_SDK_MAJOR` in `make-app-bundle.sh` (26 today),
      **not** this machine's own version. Those were the same thing until
      macOS 27 landed on the build machine: the ceiling rose with it, the
      script waved SDK 27 through, and the first build of 0.9.16 carried it
      -- a release every user still on 26 could have downloaded and then not
      been able to open. Nothing automatic caught that; this checklist line
      did, by being run. Raise the ceiling when the users have moved, not
      when this machine has.

      `make-app-bundle.sh` both picks the SDK and verifies the binary it got,
      relinking if it finds a stale one — necessary because cargo does not
      treat `SDKROOT` as an input to its freshness check, so a plain
      `cargo build` or `cargo test` leaves behind an object the next bundle
      build will happily reuse. This line is the independent check that all of
      that worked.
- [ ] `spctl -a` says **accepted**
- [ ] Version bumped in `Cargo.toml` (it is `0.1.0`; a first public release
      might reasonably be `1.0.0`, and the update check compares numbers)
- [ ] `repository` filled in in `Cargo.toml`, if the source is going public
- [ ] `LICENSE-MIT` and `LICENSE-APACHE` present (they are)
- [ ] Tested from a **different** user account, or a machine that has never run
      LiteCap: the first-launch permission flow is the one thing every user sees
      and the one thing a development machine can never test again
- [ ] `docs/MANUAL-TESTS.md` run on more than one display, at more than one
      scaling factor
- [ ] Homebrew cask regenerated and pushed to the tap **after** the disk image
      is uploaded (`scripts/make-homebrew-cask.sh`)

## The Homebrew tap

`brew install --cask litecap` is the cheapest thing that can be done about the
install path while the app is unsigned. The cask lives in a separate tap
repository; `packaging/homebrew/README.md` covers creating it and what the
cask deliberately does not do.

Per release, after the disk image is on the server:

```sh
scripts/make-homebrew-cask.sh              # reads the version and the DMG's digest
cp target/release/litecap.rb ../homebrew-tap/Casks/litecap.rb
cd ../homebrew-tap && git commit -am "litecap <version>" && git push
```

Order matters: the cask carries the SHA-256 of the disk image, so pushing it
before the image is uploaded leaves a window where `brew install` reports a
checksum failure for what is really a 404.

The cask's `livecheck` block reads the same signed `release.txt` the updater
does, so there is no second version number to keep in step — only the digest,
which the script takes from the file it was given.

## What is honest to claim on a download page

LiteCap reaches the network in exactly two places, both of them a button:
"Check for Updates", and "Send to a device" (which serves one image on the
local network, **unencrypted**, for two minutes). Both are described in the
README, and the local delivery's lack of encryption is stated in the app
itself, in the panel, every time it is used. Do not summarise this as "LiteCap
never connects to the internet" on a landing page — it was true once, it is
not true now, and a privacy claim that turns out to be stale costs more than
the feature is worth.
