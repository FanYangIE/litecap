# The second-machine test

Everything in LiteCap has been developed and tested on one Mac — one that granted
Screen Recording months ago, has one display, and has never seen the app arrive
from the internet. Three whole categories of bug cannot be found there, and all
three are things every new user meets in their first two minutes.

Run these in order. **A is the important one**; if nothing else gets done, do A.

Do **not** transfer the disk image with AirDrop: AirDrop between your own
devices does not always set the quarantine flag, and the quarantine flag is
exactly what is being tested. Use email, a web download, or a USB stick.

---

## A. First launch, as a stranger sees it

**On macOS 13 Ventura, A5–A8 are also testing a second implementation.**
`SCScreenshotManager` does not exist before macOS 14, so Ventura captures
through `CGDisplayCreateImage` behind a permission gate instead (see
`capture.rs`). If a capture there ever returns **a picture of the desktop
wallpaper with every window missing**, stop and report it — that is the exact
failure the gate exists to prevent, and it means the gate has a hole in it.

The machine must never have run LiteCap. If it has, reset the permission first:

```sh
tccutil reset ScreenCapture me.fanyang.litecap    # or your bundle id
rm -rf /Applications/LiteCap.app ~/.config/LiteCap
```

| # | Do this | Write down what happened |
|---|---|---|
| A1 | Double-click `LiteCap-0.9.0.dmg` | Does the install window open with the drag-to-Applications layout? |
| A2 | Drag LiteCap to Applications, then double-click it | **Exact wording** of whatever macOS says. Screenshot it if you can — this is the Gatekeeper verdict, and it decides how urgent notarisation is |
| A3 | If it is blocked: try to open it anyway | What did you have to do? Right-click → Open? System Settings → Privacy & Security → "Open Anyway"? How many steps? Did anything make it look unsafe or broken? |
| A4 | Once it runs, look at the menu bar | Is the crop-mark icon there? Is the menu in your system's language? |
| A4a | **Did a dark pill appear under the right end of the menu bar, saying where LiteCap is?** | Added in 0.9.0 and never seen on a real first run — this machine's own developer cannot trigger it, because it only fires when Screen Recording has never been granted. Note the wording, whether it pointed at the icon, and how long it stayed |
| A5 | Press `⌃⌥A` | LiteCap has no permission yet. What appears? |
| A5a | **On macOS 13 only: did the system's own permission prompt appear?** | It must. On 14+ ScreenCaptureKit raises it; on 13 nothing does unless LiteCap asks, and 0.9.0 shipped once without asking — the result was an app that could never be granted the permission, because TCC only lists an app after its prompt has been answered. If no prompt appears here, that regression is back |
| A6 | **Answer the system prompt with its own "Open System Settings" button**, enable LiteCap, then follow whatever LiteCap tells you | Does LiteCap explain that it has to relaunch? Does the "Relaunch" button work? |
| A6a | Note whether anything tempted you *away* from that prompt before answering it | macOS only lists an app in Screen Recording once its prompt has been answered. Reaching Settings any other way shows a list with no LiteCap in it — a dead end that a real machine walked into during development |
| A7 | After the relaunch, press `⌃⌥A` again | Does the overlay appear, frozen, with the magnifier? |
| A8 | Drag a region and press `Return`, then paste into Notes or Mail | Is the image there, sharp, the right region? |
| A9 | Open the menu → About | Is it in your language? Does it say anything untrue? |
| A10 | Settings → tick **"Start LiteCap when I log in"** | Does it stay ticked? Does anything appear in the status line under it? |
| A11 | Check System Settings › General › Login Items | Is LiteCap listed and switched on? **Does it show a developer name, or a blank?** (unsigned builds show nothing, which is worth knowing before release) |
| A12 | Restart the Mac, log back in, and press `⌃⌥A` without touching anything else | The overlay should appear. This is the whole point of A10 — a hotkey-driven app that is not running is a hotkey that does nothing |
| A13 | Untick it in Settings, then check Login Items again | Gone, or at least switched off |

**What A is really asking:** can a person who has never seen this app get from
a downloaded file to a screenshot on the clipboard, without help, without being
frightened, and without giving up? Every step where you thought "a normal
person would stop here" is worth more than a bug report.

---

## B. Delivery between two real machines

Both Macs on the same Wi-Fi. This is the first time this feature will run over
a real network rather than talking to itself.

| # | Do this | Expected |
|---|---|---|
| B1 | On machine 1: Settings → tick "Allow sending to devices on this network" | The ⤒ button appears in the editor toolbar |
| B2 | Capture, press ⤒ | The panel shows a QR code, a link, the countdown, and the "not encrypted" line |
| B3 | Does macOS ask about accepting incoming connections? | Say yes, and note whether it asks again next time |
| B4 | On machine 2: type the link into a browser | The picture appears, full width. **Not a blank frame** |
| B5 | Watch the panel on machine 1 | Flips to "Delivered" |
| B6 | On a phone: scan the QR with the camera | Page opens; press and hold the image → what does the saved file end up being called? |
| B7 | Press Stop, then reload on machine 2 | The page fails to load |
| B8 | Press AirDrop… and send to machine 2 | The AirDrop sheet appears; the image arrives |
| B9 | Turn Wi-Fi off on machine 1 and press ⤒ | It says LiteCap is not on a network it can serve on; AirDrop still works |

---

## C. Anything the one-display machine cannot see

Only if the two Macs can be connected, or the second one has a different
display setup.

| # | Do this | Expected |
|---|---|---|
| C1 | Connect the second Mac as an external display (Sidecar or a real monitor) | |
| C2 | Capture a region on the secondary display | The right pixels, at that display's resolution |
| C3 | Drag a selection **across** the boundary between the two displays | One image, both halves correct, no seam or offset |
| C4 | With the displays at different scaling, capture on each | Both sharp; neither is soft or doubled |
| C5 | Hover a window on the secondary display | It highlights and snaps correctly |
| C6 | Take 25 captures, then run `footprint -p $(pgrep -x litecap)` | Settles around 100 MB and stays flat — this is the regression test for the leak fixed in 0.9.0 |

---

## What to send back

Plain notes are fine. The most useful things, in order:

1. **The exact wording of the Gatekeeper message** in A2, and how many steps A3 took.
1. **Whether A4a's pill appeared at all**, and whether A12 survived a reboot.
2. Anywhere you thought *"a normal person would give up here."*
3. Anything in the wrong language, or worded confusingly in your language.
4. Screenshots of anything that looked wrong — taken with `⇧⌘4`, since LiteCap
   itself may be the thing that is broken.
