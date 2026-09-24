# LiteCap

**One shortcut. Capture, mark up, copy, continue.**

Press `Ctrl+Alt+A` and drag a rectangle. The selection stays where you put it,
a toolbar appears, and you can box something, draw an arrow, blur out a
password or type a label. Press Return and it is on your clipboard.

No sign-in, no chat app, no upload.

LiteCap is a menu-bar / tray-only screenshot tool written in Rust against the
native APIs of each platform. It uses no Electron and no WebView, requires no
administrator rights and starts no services.

It reaches the network in exactly two places, and both are a button you
pressed: "Check for Updates", and "Send to a device", which serves one image on
your own local network. Nothing is uploaded, nothing is collected, and there is
no timer and no background thread. See [Privacy](#privacy).

---

## Status

| Platform | Capture | Annotation editor |
|---|---|---|
| macOS 13+ (universal: Apple silicon and Intel) | Yes — AppKit + ScreenCaptureKit (14+) or Core Graphics (13) | Yes |
| Windows 10 / 11 (x64) | Yes — Win32 + GDI | Yes — GDI+ |
| Linux | No. See the Wayland notes in [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) | No |

The editor's data model, undo stack, hit-testing, toolbar layout and mosaic
algorithm live in the shared core and are covered by tests, so the two
platforms cannot drift apart in behaviour; each draws them with its own native
graphics stack. Windows reached parity on 2026-09-12.

Building on Linux produces a binary that starts, explains that the platform is
unsupported, and exits. That is deliberate: it keeps the shared core buildable
and testable on any machine.

## Install and run — macOS

> **Distributing this to other people needs one more step than building it.**
> A build signed the way development builds are signed is rejected by
> Gatekeeper, and macOS 15 removed the right-click-to-open escape hatch. See
> [docs/RELEASING.md](docs/RELEASING.md) for the Developer ID and notarisation
> procedure before you put a download link anywhere.

```bash
scripts/make-dmg.sh                       # target/release/LiteCap-0.1.0.dmg
open target/release/LiteCap-0.1.0.dmg        # then drag LiteCap onto Applications
```

The disk image opens as a normal installer window — LiteCap on the left, an
arrow, the Applications folder on the right.

Or skip the disk image and build the bundle alone:

```bash
scripts/make-app-bundle.sh                # target/release/LiteCap.app
open target/release/LiteCap.app
```

macOS will not grant Screen Recording to a bare executable — the permission is
attached to an *application identity*, not to a file — so `cargo build` on its
own produces a binary that runs, sees the menu bar, and can never capture
anything. One of the two scripts above is a required step, not a convenience.

A crop-mark icon appears in the menu bar. Then press `Ctrl+Alt+A`. To stop it:
menu bar icon → **Quit LiteCap**.

### Screen Recording, and why you have to relaunch

The first launch asks for **Screen Recording** (System Settings › Privacy &
Security › Screen & System Audio Recording). LiteCap can capture nothing until it
is granted, and it says so rather than handing you a black image.

**After granting it, relaunch LiteCap.** macOS decides whether an app may record
the screen *when the app starts*, so the copy that was running while you
flipped the switch stays blocked — this is why Apple's own permission dialogs
offer "Quit & Reopen". If LiteCap hits this, its error dialog offers to relaunch
itself and to open the right settings pane, so it is two clicks rather than a
dead end.

### If it asks again on every launch

That is what an **ad-hoc signature** does, and it is worth understanding
because it looks like a bug in the app. `codesign -s -` gives the app no
identity, so the code requirement macOS files alongside the permission is
pinned to the binary's hash:

```
$ codesign -d -r- LiteCap.app        # ad-hoc
designated => cdhash H"4cfccc4a326762a6017b1ce86c4730c53887e7d0"
```

Rebuild, the hash changes, that requirement stops matching, and TCC asks
again — while still listing LiteCap as enabled in Settings.

The fix is a signing identity that does not change when the code does:

```bash
scripts/make-signing-identity.sh    # once; no password, no sudo
```

After which the requirement is about the certificate instead, and survives
every rebuild:

```
$ codesign -d -r- LiteCap.app         # signed
designated => identifier "me.fanyang.litecap" and certificate leaf = H"a853..."
```

`make-app-bundle.sh` and `make-dmg.sh` pick that identity up automatically once
it exists, so this cannot be forgotten later; `--adhoc` opts back out. If you
already granted the permission to an ad-hoc build, clear the stale record
first:

```bash
tccutil reset ScreenCapture me.fanyang.litecap
```

`security find-identity` will show the certificate as
`CSSMERR_TP_NOT_TRUSTED`. That is expected: it is self-signed, so Gatekeeper
would not accept the app from the internet — which was already true of an
ad-hoc signature. Signing, and TCC, do not need the trust. A real Apple
Developer ID gives the same stability *and* works on other people's machines.

### A trap when checking the permission

`litecap --diagnose` run **from a terminal** can report Screen Recording as
granted when LiteCap itself has nothing. macOS attributes a permission request to
the *responsible* process, and for a binary started from a shell that is the
terminal, whose own permission is then the one being reported. The capture test
at the end of `--diagnose` is the honest check — and the only fully trustworthy
one is launching LiteCap.app normally and pressing the hotkey.

### LiteCap is not in Launchpad

That is deliberate, and it is what `LSUIElement` means: a menu bar utility has
no Dock icon, no entry in the app switcher, and no Launchpad tile. Find it with
Spotlight or in the Applications folder in Finder.

If you would rather have it in Launchpad and the Dock:

```bash
LITECAP_DOCK_ICON=1 scripts/make-dmg.sh
```

The Dock icon it gains does nothing when clicked, because LiteCap has no main
window to bring forward — which is the reason the default is the other way.

LiteCap does not install a login item. To have it running after a restart, add it
yourself in System Settings › General › Login Items.

The app and disk image are signed **ad-hoc**, which is enough to install and
run on machines you control. Two consequences worth knowing:

* An ad-hoc signature changes with every build, and the Screen Recording
  permission follows the signature, so macOS may show LiteCap as un-permitted
  again after a rebuild. Toggle it off and on once in Settings.
* Gatekeeper will refuse an ad-hoc-signed app that arrives with a quarantine
  flag — that is, one *downloaded* rather than built locally. Handing the disk
  image to other people needs a Developer ID identity and notarisation:

  ```bash
  scripts/make-dmg.sh --sign "Developer ID Application: NAME (TEAMID)"
  xcrun notarytool submit target/release/LiteCap-*.dmg \
      --apple-id you@example.com --team-id TEAMID \
      --password APP_SPECIFIC_PW --wait
  xcrun stapler staple target/release/LiteCap-*.dmg
  ```

  Change `LITECAP_BUNDLE_ID` in `scripts/make-app-bundle.sh` before you do; the
  default `me.fanyang.litecap` is a placeholder, and TCC keys its permission off
  it.

`LiteCap.app/Contents/MacOS/litecap --diagnose` prints the screens LiteCap can see, their
scales, and the permission state. It is the quickest way to check a
multi-monitor or mixed-density setup.

## Install and run — Windows

LiteCap is a single executable. There is no installer.

1. Copy `litecap.exe` anywhere you like — a folder in your user profile, a USB
   stick, wherever.
2. Run it. A crop-mark icon appears in the notification area. No window opens.
3. Press `Ctrl+Alt+A`.

To stop it: right-click the tray icon → **Quit**.

LiteCap does not add itself to startup. If you want it running after a reboot,
put a shortcut in your own Startup folder
(`Win+R` → `shell:startup`) — that stays entirely under your control.

Because the executable is unsigned, SmartScreen will warn the first time you
run it (**More info → Run anyway**). Code signing needs a certificate that a
source release cannot ship.

## Keys

| Key | What happens |
|---|---|
| `Ctrl+Alt+A` | Freeze the screen and start a region selection |
| hover a window | The whole window is offered, ready to be taken with one click |
| drag | Select by hand. The live size is shown next to the selection |
| release | The selection stays put and the toolbar appears |
| drag a grip | Adjust the crop |
| drag a mark | Moves that mark, whatever tool is selected; empty canvas draws, or moves the crop when no tool is |
| drag a mark's grip | Resizes it. Corners change the proportions, edges change one dimension |
| double-click a label | Re-opens it for retyping |
| **⤒** | Offer the capture to another device (only when delivery is on) |
| `Return` / double-click / **✓** | Copy to the clipboard and close |
| `⌘S` / `Ctrl+S` / **⤓** | Copy *and* open "Save as" |
| `⌘Z` / `Ctrl+Z`, add `⇧` to redo | Undo, redo |
| `Esc` / right-click / **✕** | Cancel. Nothing is copied, nothing is written |

`Ctrl+Alt+A` means Control + Option + A on a Mac. `Cmd`, `Command` and `Win`
are all accepted spellings for the same modifier in the config file, so one
config works on both platforms.

The menu bar item has **Capture region**, **Capture and save as…**,
**Settings…**, **Check for updates…**, **About** and **Quit**. Clicking the
icon opens that menu on both platforms, with either mouse button — the hotkey
is how you capture without going through it.

## Settings

**Settings…** in the menu (macOS) opens one small window with four things:

| Setting | Notes |
|---|---|
| Capture shortcut | Click the button, then press the combination you want |
| Language | Applied immediately — the window relabels itself |
| Dimming | How dark the un-selected area gets |
| Confirmation | Whether the brief "Copied" note appears |
| Local delivery | Whether the editor offers ["Send to a device"](#sending-to-another-device). Off by default |

Recording a shortcut is literal: whatever you press is what you get. LiteCap
releases its own shortcut while the window is open, so you can press the
current one to re-record it, and it asks the system for the new combination
before accepting it — if another app already owns it, the window says so and
keeps waiting instead of leaving you with a shortcut that silently does
nothing. A combination with no modifier is refused for the same reason: it
would take that key away from every other application. Function keys are the
exception. `Esc` cancels the recording; `Esc` again closes the window.

Changing a setting is the **one** thing that makes LiteCap write a file, and it
writes exactly the file described under [Configuration](#configuration) — the
same one `litecap --config-path` names and the one the uninstall instructions
delete. Windows has no settings window yet; edit the config file directly.

## Snapping to a window

Press the shortcut and move the pointer over a window: the whole window lights
up with its size next to it, and **one click takes it**. It is the fastest
capture LiteCap can do — no aiming, no trimming the edges afterwards — and it is
what you want most of the time you are sending someone a picture of an app.

The window in front wins where two overlap, because that is the one you can
see. Start dragging instead and the highlight gets out of the way: a drag is
always a drag. Whatever you take, the crop is still yours to adjust — the
grips are right there in the editor.

**This needs no extra permission.** The window geometry comes from the window
server's own list, which any process may read. LiteCap deliberately does *not*
use the Accessibility API to find windows: that would put a screenshot tool on
the list of applications allowed to watch every keystroke you type, to save
nothing. LiteCap asks for rectangles and never reads window titles.

Only ordinary application windows are offered — the Dock, the menu bar and the
menu-bar status items are not. The Dock is the reason for the rule: its window
covers the entire screen even though what you see is a strip at the bottom, so
offering it would mean every hover snapping to the whole display. Drag those by
hand.

## Sending to another device

Off until you turn it on, in **Settings › Allow sending to devices on this
network**. Once it is on, the editor toolbar grows one button — ⤒ — between
undo and "Save as".

Pressing it copies the capture to the clipboard as usual and opens a panel with
a **QR code**. Point the other device's camera at it, and its browser opens one
page containing the picture; press and hold to save it. There is nothing to
install on the phone, nothing to pair, and no account anywhere.

The panel also offers **AirDrop**, which is the better answer between Apple
devices: it is encrypted, peer-to-peer, and needs no network at all. LiteCap asks
macOS for that one service rather than opening the whole share sheet, which
would put Mail and Messages — and therefore the internet — inside a feature
that says it is local.

### What is actually happening

While that panel is open, and only while it is open, LiteCap listens on a random
port on your local network and serves exactly two things: the page, and the
image. The address contains a 128-bit random token that is the whole of the
authentication. After **two minutes** the offer closes by itself; pressing
Stop, or closing the panel, closes it immediately. Nothing is written to disk —
the image is served from the same buffer that went to your clipboard — and
nothing is remembered afterwards: no history, no device list, no keys.

### The honest part: it is not encrypted

**The image travels in the clear on your local network.** Someone on the same
network who can capture traffic can read it. That is realistic on open Wi-Fi
and on a WPA2 network whose password they also know; much less so on a switched
wired network or WPA3.

This is a deliberate choice, and the alternatives were worse. A self-signed
HTTPS certificate makes the phone show a full-page "Not Private" warning, and
teaching people to tap through certificate warnings costs more than it saves.
Encrypting in the page with a key in the URL fragment does not work at all:
`crypto.subtle` only exists in a secure context, which `http://192.168.x.x`
is not. Shipping an AES implementation in JavaScript would be home-grown
cryptography, which this project does not do.

So: an unguessable one-shot URL, a two-minute window, your own network, and a
line in the panel that says all of this every time you use it. On a network you
do not trust, use AirDrop or "Save as" instead.

LiteCap never becomes reachable from the internet: it binds to a private address,
advertises nothing (no Bonjour, no broadcast), and speaks no port-mapping
protocol. A port scanner on your network that guesses at the address gets a
handful of 404s and then silence — after twenty misses the offer stops
answering entirely.

## The toolbar

From the moment a capture opens, a **magnifier** follows the pointer: an 8x
view of the frozen frame with a crosshair on the exact pixel under the cursor,
its coordinates, the colour there, and the two keys that take it. The pointer
covers the pixel it is on, and an edge one point out is invisible until you
paste the result — the magnifier is how you frame to the pixel rather than by
eye. It flips to the other side of the pointer near a screen edge, and
disappears once the region is framed.

**C** puts the colour under the crosshair on the clipboard, and **Shift+C**
switches between `#RRGGBB` and `255, 128, 0`. Taking a colour ends the capture:
the readout shows a tick for long enough to be seen, the overlay leaves, and a
confirmation names what was copied. It ends there on purpose — staying would
leave the colour one Return away from being replaced by the image, and losing
it that way is silent.

Releasing the drag leaves the crop in place and opens the tool row. **Nothing
is selected yet**, because there is no way to know what you want to do with a
screenshot you have just framed — so nothing is highlighted, and dragging
inside the crop still moves it.

```
row one, always:     □  ○  ↗  ✎  ▨  T  ① │ ↶ │ ▣ ⤓  ✕  ✓
                     rect              undo  save  │  copy
                        ellipse           backdrop cancel
                           arrow
                              pen
                                 mosaic
                                    text
                                       numbered marker

row two, after choosing a tool:
   drawing tools →   ● ● ● ● ● ● ● ● │ ▪ ● ⬤      colour, then weight
   mosaic       →                     ▪ ▨ ▩      block size only, no colour
   text         →   ● ● ● ● ● ● ● ● │ ᴀ A A      colour, then font size
   numbered     →   ● ● ● ● ● ● ● ● │ ▪ ● ⬤      colour, then marker size
```

The numbered marker places a filled disc with a number in it, counting up on
its own: 1, 2, 3 as you click. The number comes from one past the highest
already down, so undoing the last one hands its number back, while deleting one
from the middle of a series does not produce a duplicate. The digit is drawn in
black or white, whichever stays readable on the colour you chose.

The backdrop button is a toggle rather than an action, and it changes what is
**exported**, not what is on screen: padding, a rounded corner and a soft
shadow, on a gradient taken from the capture's own edges. Nothing on the
overlay moves when it is switched, because the crop has not changed; the lit
button is the feedback. Copy, Save as, Pin and Send all get the same result.

The **✕** beside the tick does what `Esc` does: the capture is dropped and
nothing is copied. The two ways out of the editor are a pair and sit as one,
so the cross is drawn in red against the tick's green — with them adjacent,
colour is what has to tell them apart. `Esc` and a right-click still do the
same thing, and were the only ways before; this is the one that can be found
without being told about.

A pinned capture floats above everything until you put it away. **Hover it and
press the ✕ in its top-left corner**; double-click, right-click and `Esc` all
still work, and were the only ways before. The button shows only while the
pointer is on the pin — one parked permanently in the corner would cover part
of what was worth keeping on screen — and a pin too small to carry it without
hiding most of itself gets none, so those still close the other three ways.

Choosing a tool opens a second row with the options *that tool* actually has.
The mosaic has no colour, because it replaces pixels with an average of their
neighbours; text sizes itself rather than taking a stroke weight. Pressing the
selected tool again closes the second row and hands dragging back to moving the
crop.

### Changing a mark after you have drawn it

**Press on a mark and drag it. There is no mode to leave first** — the tool
stays in your hand, and pressing on a rectangle, an ellipse, an arrow, a pen
stroke, a mosaic stroke, a label or a numbered marker picks *that* mark up. Only a press clear of
every mark draws a new one. The cursor says which it will be: an open hand over
a mark, a crosshair everywhere else.

**Double-click a label to retype it.** The field re-opens with the old wording
selected, in the colour and size it was written with; `Esc` leaves it as it was.
A double-click anywhere else still finishes the capture.

**Drag a grip to resize it.** The mark you last drew or pressed shows eight
small square grips — white with a dark edge, so they cannot be confused with
the crop's round green ones. A corner changes the size and the proportions at
once, an edge changes one dimension only, and dragging a grip through the mark
flips it rather than turning it inside out. An arrow has three grips instead:
one at each end, and one in the middle of the shaft that bends it. The shaft
passes exactly through wherever that middle grip is dragged to, and the head
turns to follow the curve; dragging it back onto the line between the two ends
makes the arrow straight again. A freehand pen or mosaic stroke is *scaled* inside its box, so
a squiggle stretches and keeps its shape; its line stays the weight it was
drawn with. Pressing anywhere off the mark puts the grips away.

A label and a numbered marker have no grips: their size comes from the toolbar,
chosen before they are placed. Scaling a marker by a drag would also break the
one thing a numbered series has to do, which is look identical all the way
down. A label's size is its font size. Double-click to retype it, or undo and write it again at another
size.

`⌘Z` undoes any of this a step at a time — a move puts the mark back where it
was, a resize restores its shape, and an edit puts the old wording back. None
of them delete anything.

Two details are deliberate:

* **Outlines are grabbed by their edge, not their middle.** An empty rectangle
  is see-through: a press inside it belongs to whatever you can see through it,
  which is usually the crop. Text and mosaic strokes cover what is under them,
  so all of their area is theirs.
* **A new mark cannot start on top of an existing one**, because that press
  grabs the mark instead. Start it a few points clear. This is the price of not
  having a mode, and it is the cheaper of the two.
* **A mark's grips sit on top of the crop's**, so a mark drawn right up to the
  edge of the crop can still be resized. Press off the mark first if it is the
  crop you meant to adjust.

Marks stop at the edge of the crop instead of sliding out of the picture, and
they keep their size and shape while they move: dragging never deforms a
stroke.

* **Releasing the drag no longer finishes the capture.** That is the cost of
  having an editor at all: something has to say "done", and it is `Return`, a
  double-click inside the crop, or ✓. (A double-click that lands on a label
  edits the label instead.) `Esc` still leaves without writing anywhere.
* **Mosaic is a brush**: drag over what should be unreadable. A stroke keeps
  the granularity it was drawn with, so changing the size later does not
  re-scramble earlier strokes.
* **Text** opens a real macOS text field, so input methods work — typing
  Chinese, Japanese or Korean behaves exactly as it does anywhere else, and
  `Return` confirms a candidate rather than finishing the capture while a
  composition is in progress.
* Annotations are stored in points and rasterised at the display's own
  density, so a 4-point arrow is 4 points thick on every screen and stays
  crisp on Retina.
* The application icon and the toolbar icons are both drawn in code — the app
  icon is rendered from geometry at every size macOS asks for rather than
  resampled from one master, so the 16-point icon in a Finder list is as clean
  as the 512. There are no image files in the repository at all.
* The toolbar icons are vector paths in `litecap-core`, drawn in code rather than
  shipped as images — so there are no binary assets in the repository, the two
  platforms cannot end up with different-looking toolbars, and a test can
  assert that every button actually draws something.

## Privacy

* **LiteCap reaches the network in exactly two places, and both are a button you
  pressed.** One is "Check for Updates" in the menu. The other is "Send to a
  device", which serves one image on your own local network and stops when you
  close the panel — see [Sending to another device](#sending-to-another-device).
  There is no timer, no launch-time ping and no background thread; a build with
  no update feed compiled in cannot check at all, and says so, and an install
  that never switches delivery on never opens a socket.
* **LiteCap does not upload screenshots.** There is nowhere for them to go: no
  account, no server of ours, no relay. A local delivery goes from your machine
  to your other device directly, over your own network, and leaves no copy
  anywhere.
* **LiteCap collects no data.** No telemetry, no analytics, no crash reporting,
  no unique identifier, no account. An update check sends nothing about you
  either: it is a plain GET of a text file and, if you accept an update, of a
  disk image. No version report, no identifier, no usage data. What a server
  can infer is what any web server sees — that some IP asked for a file.
* **LiteCap keeps no history.** A capture exists in memory long enough to be
  encoded onto the clipboard, then its buffer is zeroed and freed. Nothing
  records what you captured, when, or where you sent it.
* **LiteCap writes no screenshot to disk** unless you choose a path in the "Save
  as" dialog yourself. No temp file, no auto-save folder, no cache. (Installing
  an update is the one time LiteCap uses a temporary directory at all, for the
  disk image it just downloaded, and it deletes it when it is done.)
* **LiteCap does not read your files.** It never enumerates directories; the only
  path it ever touches is one you pick in a system dialog, plus its own
  optional config file.
* **LiteCap requires no administrator rights.** On Windows it asks for no
  permission at all. On macOS it asks for exactly one — Screen Recording,
  without which no screenshot tool can function — and deliberately *not*
  Accessibility: the global hotkey uses `RegisterEventHotKey`, which asks the
  window server about one key combination, rather than an event tap that would
  see every keystroke you type.

The one thing on this page that needs a caveat rather than a promise is local
delivery, and it is spelled out where the feature is described: **the image
travels unencrypted on your local network**. LiteCap says so in the panel itself,
every time.

## Updating

The menu has **Check for Updates…**. Nothing happens until you pick it.

What happens then is deliberately paranoid, because an updater that downloads
and runs code is the most dangerous thing in an application:

1. LiteCap fetches a small manifest and a **detached Ed25519 signature** over
   exactly those bytes.
2. The signature is checked against a public key **compiled into the binary** —
   not read from a config file, which an attacker could edit. Nothing in the
   manifest is believed before this passes.
3. The download is checked against the SHA-256 in the signed manifest, so the
   signature covers the payload too.
4. Before anything is replaced, the new application's **code signature must
   match the running one's**. A differently signed app is a different app to
   macOS: it would lose your Screen Recording permission, and it would mean the
   update channel could swap LiteCap's identity out from under you.
5. Only then is the app swapped, with the old copy kept until the new one is
   in place so a failure cannot leave nothing installed.

Verification uses `ed25519-dalek` and `sha2`. Nothing here is hand-rolled
cryptography.

### Publishing an update

```bash
scripts/make-update-key.sh                  # once; prints the public key
export LITECAP_UPDATE_FEED=https://example.com/litecap/release.txt
export LITECAP_UPDATE_PUBLIC_KEY=<the hex it printed>
scripts/publish-release.sh --notes "What changed"
```

That produces the disk image, `release.txt` and `release.txt.sig`. Upload all
three; installed copies do the rest.

The private key is the only thing that can authorise an update, so anyone
holding it can make every install download and run whatever they like. Keep it
the way you keep an SSH key. A build made without `LITECAP_UPDATE_FEED` and
`LITECAP_UPDATE_PUBLIC_KEY` has no update path at all — which is the right default
for a build you are not publishing.

## Languages

LiteCap ships in 19 languages and follows the system's preferred language by
default:

English · 简体中文 · 繁體中文 · 日本語 · 한국어 · Español · Français · Deutsch ·
Português · Русский · Italiano · Nederlands · Polski · Türkçe · Tiếng Việt ·
ไทย · Bahasa Indonesia · हिन्दी · العربية

Pin one in the config file if you would rather:

```toml
language = "ja"      # or "auto" to follow the system
```

Every language is a struct literal in `litecap-core/src/i18n.rs`, so adding a
string to the interface breaks the build until every language defines it — a
half-translated release cannot ship, and nothing can silently fall back to
English. Tests also check that no string is blank and that every `{}`
placeholder survives translation.

Two honest caveats. The translations were written by the author of the code
rather than by native speakers: they are deliberately short and literal, but
each deserves a pass from someone who actually speaks the language. And while
Arabic text renders correctly, LiteCap's own toolbar is a row of icons that stays
in left-to-right order.

## Configuration

LiteCap creates a config file **only** when you change something in
[Settings](#settings) — never at launch, never on a timer. Defaults live in the
code, and an install you never open the settings of writes nothing at all. You
can also write the file yourself; there are exactly two places it can live:

| Mode | Path (Windows) | Path (macOS) | Wins when |
|---|---|---|---|
| Portable | `litecap.toml` next to `litecap.exe` | `litecap.toml` next to the executable | it exists |
| Per-user | `%APPDATA%\LiteCap\litecap.toml` | `~/.config/LiteCap/litecap.toml` | no portable file exists |

Run `litecap --print-config` to see a documented file with the current values,
and `litecap --config-path` to see which file (if any) is in use. When Settings
writes the file, it writes it to the portable path if a portable file already
exists, and to the per-user path otherwise — the same file LiteCap would read.

```toml
# Global capture hotkey. Modifiers: Ctrl, Alt, Shift, Win.
hotkey = "Ctrl+Alt+A"

# How much the overlay darkens the un-selected area (0-100).
overlay_dim_percent = 45

# Show the brief confirmation after copying.
show_confirmation = true
```

An unreadable or invalid setting never breaks capture: the value falls back to
the default and LiteCap tells you which lines it ignored.

## Known limitations

* **Hardware-protected content captures as black.** On Windows, LiteCap uses GDI
  `BitBlt`, which cannot read DRM-protected video surfaces (Netflix in some
  browsers) or a few hardware-overlay paths — the documented cost of not
  pulling in a Direct3D/DXGI stack. macOS refuses to capture protected content
  too, at the compositor.
* **macOS colours are converted to sRGB.** LiteCap writes untagged PNGs, and an
  untagged file is read as sRGB everywhere, so a capture from a Display P3
  screen is converted rather than carrying numbers no one will interpret
  correctly. Very saturated colours may differ slightly from what macOS's own
  screenshot tool produces.
* **Granting Screen Recording needs a relaunch**, and that is macOS, not LiteCap:
  the decision is made once, at process start. LiteCap detects the failure and
  offers to restart itself rather than leaving you to work it out.
* **macOS 13 captures through a different API, and it is the weaker one.**
  ScreenCaptureKit's one-shot screenshot call arrived in macOS 14; on 13 there
  is only the deprecated `CGDisplayCreateImage`. That call has a nasty
  property: **without Screen Recording permission it does not fail.** It
  returns the desktop wallpaper with every other window removed — a convincing
  blank screenshot, which is worse than an error. So on 13, and only on 13,
  LiteCap checks the permission before capturing and refuses rather than
  guesses. On 14 and later nothing is checked in advance: ScreenCaptureKit
  reports its own failures honestly, and a preflight there would refuse
  captures that would have worked.
* **Local delivery is unencrypted, one-way and same-network only.** It sends;
  it never receives. If the two devices are not on the same network the honest
  answer is that they are not — there is no relay to fall back to, and there
  will not be one.
* **AirDrop names the file itself.** LiteCap hands AirDrop the image in memory
  rather than writing a temp file, which keeps the "no screenshot touches disk"
  promise but loses the `LiteCap <date>.png` name. The QR path keeps the name.
* **Window snapping follows the window server, not the app.** A window that
  draws its own shadow, or claims a different shape than it fills, is offered
  as the rectangle the system reports — usually a few points larger than the
  visible frame. Adjust with the crop's grips if the edge matters.
* **The hotkey can be taken.** `RegisterHotKey` is first-come-first-served. If
  another app already owns `Ctrl+Alt+A`, LiteCap says so at startup and keeps
  working from the tray; change `hotkey` in the config to fix it.
* **No capture over the secure desktop.** Nothing user-mode can screenshot the
  UAC prompt, the lock screen, or Ctrl+Alt+Del. The overlay closes if one of
  those appears.
* **Windows 8.1 and older** fall back to system-DPI awareness rather than
  per-monitor, so coordinates on a mixed-DPI setup may be off. Only Windows 10
  and 11 are supported.
* **No numbered-step markers, gaussian blur, window detection, scrolling
  capture, OCR, recording or upload.** These are out of scope by design, not
  missing. The editor covers marking something up and sending it; it is not a
  drawing application.
* **Annotations are not editable once drawn** — there is no select-and-move.
  Undo is the way back, which is what these tools are actually used for.
* **A capture is not instantaneous on macOS.** ScreenCaptureKit takes about
  50 ms to return one 6-megapixel Retina display once warm, and around 150 ms
  the first time, when it also has to enumerate what is shareable — that
  enumeration is cached until the displays change. The overlay appears only
  after the frame is in hand, which is the price of never having the overlay
  itself in the screenshot. The Windows GDI path is faster.
* **Memory.** Idle, LiteCap holds no frame at all: about 3 MB resident on Windows,
  and roughly 60 MB on macOS, which is AppKit's floor rather than LiteCap's. While
  the overlay is up it holds around 8 bytes per captured pixel (the frozen
  frame plus a compositing copy) — about 50 MB for one Retina display, about
  100 MB for a dual-4K desktop — all released the moment the overlay closes.

## Building

Requires a stable Rust toolchain (1.82+); on Windows the MSVC build tools, on
macOS the Xcode command line tools.

```bash
cargo build                      # debug
cargo build --release            # target/release/litecap[.exe]
scripts/make-app-bundle.sh       # macOS: target/release/LiteCap.app
scripts/make-dmg.sh              # macOS: target/release/LiteCap-<version>.dmg
```

The disk image is built with `hdiutil` and laid out by scripting Finder, both
of which ship with macOS, so there is nothing to install first. The layout pass
needs permission to control Finder — macOS asks the terminal once. If that is
refused, or there is no Finder (CI), the image is still built and still works;
it just opens as a plain window. `--plain` skips the pass deliberately.

The release profile optimises for size (`opt-level = "z"`, LTO, stripped).

### Tests

```powershell
cargo test              # all automated tests
cargo clippy --all-targets
cargo fmt --all --check
```

From a Mac you can still type-check and lint the whole Windows backend without
a Windows box — no linker needed, so this is worth running before every commit:

```bash
rustup target add x86_64-pc-windows-msvc
cargo check --target x86_64-pc-windows-msvc --all-targets
cargo clippy --target x86_64-pc-windows-msvc --all-targets
```

The automated suite covers the parts where bugs actually live: virtual-desktop
geometry with negative and mixed-density coordinates, cropping a selection that
spans a Retina and a non-Retina display, the selection and editor state
machines (resize grips that flip through their own edges, strokes clamped to
the crop, undo/redo), toolbar layout and hit-testing, the mosaic algorithm, DIB
and PNG encoding byte layouts, the AppKit coordinate flip, hotkey key-code
tables for both platforms, config parsing, and the capture flow's guarantees
(cancel writes nothing; a normal capture never touches disk). The renderer has
its own tests that draw a document and check *which pixels moved*, so a shape
landing in the wrong place fails the build.

There is also a scripted end-to-end smoke test that opens the real overlay,
posts synthetic events through it — drag, click the rectangle tool, draw,
Return — and checks the committed image came back at native density with the
chosen colour in it:

```bash
cargo build --release --example overlay_probe
cp target/release/examples/overlay_probe target/release/LiteCap.app/Contents/MacOS/
codesign --force --sign - target/release/LiteCap.app
target/release/LiteCap.app/Contents/MacOS/overlay_probe
```

The things a test cannot assert — that the overlay looks right on a 150% monitor,
that a global hotkey fires over a full-screen game — are in
[`docs/MANUAL-TESTS.md`](docs/MANUAL-TESTS.md).

## Uninstalling / clean removal

### macOS

Quit LiteCap from the menu bar, then drag `LiteCap.app` out of `/Applications` to
the Trash. That is the whole procedure — there is no uninstaller because there
is nothing else to remove. If you created a config file, delete `~/.config/LiteCap/` too, and if
you added a Login Item, remove it.

macOS keeps its own record of the Screen Recording permission you granted. It
is the system's, not LiteCap's, and it is removed with the minus button in System
Settings › Privacy & Security › Screen & System Audio Recording.

Verify nothing is left:

```bash
pgrep -fl litecap                                  # no process
ls ~/Library/LaunchAgents | grep -i litecap        # no launch agent
defaults domains | tr "," "\n" | grep -i litecap   # no preference domain
ls ~/Library/Application\ Support | grep -i LiteCap # no support directory
ls ~/Library/Saved\ Application\ State | grep -i litecap
ls ~/.config/LiteCap 2>/dev/null                   # only if you changed a setting
```

LiteCap writes nothing to `~/Library/Preferences`, `~/Library/Caches`,
`~/Library/Application Support`, or `/Library`. Local delivery adds nothing to
this list: it stores no keys, no device list and no history, so the only trace
it can leave is the `transfer_enabled` line in the config file above.

### Windows

Delete `litecap.exe`. That is the whole procedure.

If you also created a config file, delete `%APPDATA%\LiteCap\` (or the portable
`litecap.toml`). If you made a Startup shortcut yourself, delete that too.

### Verifying that nothing is left behind

Quit LiteCap from the tray, then run these in PowerShell. Every one should come
back empty.

```powershell
# 1. No process survives
Get-Process litecap -ErrorAction SilentlyContinue

# 2. No service was installed
Get-Service | Where-Object { $_.Name -like '*litecap*' }

# 3. No scheduled task was created
Get-ScheduledTask | Where-Object { $_.TaskName -like '*LiteCap*' }

# 4. No startup entry was written
Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' |
  Select-Object -Property *litecap*
Get-ChildItem "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Startup"

# 5. No registry keys of its own
Get-Item 'HKCU:\Software\LiteCap' -ErrorAction SilentlyContinue

# 6. The only data directory it can ever create
Test-Path "$env:APPDATA\LiteCap"   # False unless you created a config file
```

LiteCap writes nothing to `%LOCALAPPDATA%`, `%TEMP%`, `%PROGRAMDATA%`, the
registry, or the event log.

## Documentation

| File | What it is for |
|---|---|
| [docs/RELEASING.md](docs/RELEASING.md) | Signing, notarisation, the update server, and the pre-release checklist |
| [docs/FIRST-RUN-TEST.md](docs/FIRST-RUN-TEST.md) | What to run on a machine that has never seen LiteCap — the tests a development machine cannot do |
| [docs/MANUAL-TESTS.md](docs/MANUAL-TESTS.md) | The full manual matrix, by feature |
| [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) | Why the code is shaped the way it is, including the traps it has already fallen into |
| [docs/TRANSFER-DESIGN.md](docs/TRANSFER-DESIGN.md) | The reasoning behind local delivery, and what was rejected |
| [docs/WINDOWS-PARITY.md](docs/WINDOWS-PARITY.md) | What the Windows build is still missing, in order |

## Layout

```
crates/
  litecap-core/       pure logic — geometry, selection, frames, pixels, the
                   annotation model, the editor state machine, toolbar layout,
                   config. No unsafe, no I/O, builds and tests on any host.
  litecap-platform/   the OS boundary — one trait, one module per platform.
                   Every line of unsafe in the project lives here.
  litecap-app/        wiring: config, menu events, the capture flow.
scripts/
  make-app-bundle.sh   macOS: build and sign LiteCap.app, icon included.
  make-update-key.sh   macOS: the Ed25519 key releases are signed with.
  publish-release.sh   macOS: build a release and its signed manifest.
  make-dmg.sh          macOS: wrap that bundle in an installable disk image,
                       laid out as an installer window.
  make-signing-identity.sh  macOS: a stable self-signed identity, so granted
                       permissions survive a rebuild. The build scripts use it
                       automatically once it exists.
  dmg_background.py    draws that window's background; generated, not committed.
examples/
  overlay_probe.rs     drives the overlay end to end with synthetic events.
  make_icon.rs         renders the app icon at every size macOS asks for.
  site_shots.rs        draws the overlay into a bitmap instead of a window,
                       which is the only way to photograph an interface that
                       lives above the screen capture. Needs --features shots.
site/
  build.py             renders the page in nineteen languages from one
                       template and one string table.
  make-og.py           the social card each language shares with.
  make-shots.py        the pictures of LiteCap at work that the page shows:
                       Chrome draws the desktop, site_shots draws LiteCap on
                       top of it, and the result is cropped and encoded.
  shotsrc/             what those pictures are made of — the document in the
                       window, the desktop around it, and one file per scene
                       saying where the marks go.
docs/
  ARCHITECTURE.md  decisions, trade-offs, and the port that does not exist yet.
  MANUAL-TESTS.md  the checks a machine cannot run for you.
```

## Licence

MIT OR Apache-2.0.
