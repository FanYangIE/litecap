# Manual test checklist

The automated suite (`cargo test`) covers geometry, the selection state
machine, clipboard byte layouts, config parsing and the capture flow's
guarantees. What it cannot cover is anything involving a real display, a real
compositor or a real permission prompt. Those are here.

Sections A-H are the Windows checklist, M covers macOS, and N the annotation
editor (macOS only for now). Run the
relevant list on a fresh machine before calling a build releasable. Each item
says what to do and what "pass" means.

`litecap --diagnose` prints the screens LiteCap can see, their two scales, and (on
macOS) the permission state. Run it first on every machine: it turns most of
the coordinate checks below into a comparison against a number you can read.

## A. Startup and footprint

| # | Do this | Pass |
|---|---|---|
| A1 | Run `litecap.exe` as a standard (non-admin) user | Tray icon appears, no UAC prompt, no window |
| A2 | Check Task Manager → Details | One `litecap.exe`, no child processes |
| A3 | Leave it idle for 10 minutes with Task Manager open | CPU stays at 0%, memory does not grow |
| A4 | Open Resource Monitor → Network while idle | `litecap.exe` never appears |
| A5 | Run a second copy of `litecap.exe` | It exits immediately; the first keeps working; only one tray icon |
| A6 | Run `litecap.exe --config-path` with no config file | Says no config file exists; `%APPDATA%\LiteCap` was **not** created |

## B. The hotkey

| # | Do this | Pass |
|---|---|---|
| B1 | Press `Ctrl+Alt+A` from the desktop | Overlay appears within a fraction of a second |
| B2 | Press it with Explorer, a browser, Word and a terminal in the foreground | Works in every one |
| B3 | Press it over a **full-screen** game or video player | Either works, or fails cleanly with no hang. Note which |
| B4 | Hold `Ctrl+Alt+A` down for three seconds | Exactly **one** overlay; no burst of captures |
| B5 | Press `Ctrl+Alt+A` again while the overlay is already up | Nothing happens; no second overlay is queued |
| B6 | Start another app that owns `Ctrl+Alt+A`, then start LiteCap | LiteCap explains the conflict and still runs from the tray |
| B7 | Set `hotkey = "Ctrl+Shift+F9"` in a config file and restart | New hotkey works; `Ctrl+Alt+A` does not |

## C. Selection and coordinates

Do C1–C6 on **each** of: a single monitor at 100%; two monitors at 100% + 150%;
two monitors where the secondary is positioned **left of** and **above** the
primary; and a single monitor at 200%.

| # | Do this | Pass |
|---|---|---|
| C1 | Drag a rectangle around a known target (e.g. a dialog box) | The pasted image contains exactly that target, no offset, no scaling |
| C2 | Drag right-to-left and bottom-to-top | Same rectangle as dragging the other way |
| C3 | Watch the size badge while dragging | Numbers match the pixel size of the pasted image |
| C4 | Drag a selection that **crosses** the boundary between two monitors | The image contains both halves, correctly joined, with no black band |
| C5 | Select on the monitor that is left of / above the primary | Correct pixels — not a region from the other screen |
| C6 | Drag past the edge of the desktop and release outside it | Selection is clamped to the desktop; no crash, no black edge |
| C7 | Change display scaling (Settings → Display) while LiteCap is running, then capture | Coordinates still correct |
| C8 | Unplug a monitor while LiteCap is running, then capture | No crash; the remaining screen works |

## D. Clipboard fidelity

| # | Do this | Pass |
|---|---|---|
| D1 | Capture, then paste into **Paint** | Correct image, correct size, correct colours |
| D2 | Paste into **Word** or **Outlook** | Image appears — **not** a blank/transparent rectangle |
| D3 | Paste into **Chrome/Edge** (e.g. a webmail composer) | Correct image |
| D4 | Paste into an app that prefers PNG (Figma, Slack, Teams) | Correct image |
| D5 | Capture a region containing a hard colour edge and zoom in on the paste | No off-by-one row/column, no smearing at the right edge |
| D6 | Capture a 1-pixel-wide tall region | Correct; no crash and no stride corruption |
| D7 | Run a clipboard manager, then capture | Copy still succeeds (LiteCap retries a locked clipboard) |

## E. Cancel and "nothing on disk"

| # | Do this | Pass |
|---|---|---|
| E1 | Put a known text on the clipboard. Press `Ctrl+Alt+A`, then `Esc` | Clipboard still holds the text — LiteCap did not overwrite it |
| E2 | Same, but right-click instead of `Esc` | Same |
| E3 | Press `Ctrl+Alt+A` and single-click without dragging | Cancels; clipboard untouched |
| E4 | Press `Ctrl+Alt+A`, then `Win+D` or `Win+L` | Overlay closes cleanly; nothing captured |
| E5 | Take ten captures. Then search the disk | No screenshot anywhere: check `%TEMP%`, `%LOCALAPPDATA%`, `%APPDATA%`, Pictures, and the folder holding `litecap.exe` |
| E6 | Take a capture, then check `%APPDATA%\LiteCap` | Still does not exist |

A practical way to run E5:

```powershell
# Before capturing
$before = Get-ChildItem $env:TEMP, $env:LOCALAPPDATA, $env:APPDATA -Recurse -File -ErrorAction SilentlyContinue |
          Select-Object -ExpandProperty FullName
# ... take ten captures, cancel a few ...
$after  = Get-ChildItem $env:TEMP, $env:LOCALAPPDATA, $env:APPDATA -Recurse -File -ErrorAction SilentlyContinue |
          Select-Object -ExpandProperty FullName
Compare-Object $before $after | Where-Object { $_.InputObject -like '*litecap*' -or $_.InputObject -like '*.png' }
```

## F. Save as

| # | Do this | Pass |
|---|---|---|
| F1 | Press `Ctrl+Alt+A`, press `Ctrl+S`, drag, release | Badge showed "Save as…" before release; dialog opens; clipboard *also* has the image |
| F2 | In the dialog, press Cancel | No file written; the clipboard copy still stands |
| F3 | Save to a path with non-ASCII characters (e.g. `截图.png`) | File written correctly and opens in an image viewer |
| F4 | Save over an existing file | Overwrite prompt appears |
| F5 | Use the tray menu's **Capture and save as…** | Same behaviour as F1 without touching the keyboard |
| F6 | Check the suggested filename | Matches local wall-clock time, sorts chronologically, contains no `:` |

## G. Tray, confirmation, shutdown

| # | Do this | Pass |
|---|---|---|
| G1 | Look at the tray icon at 100% and at 200% scaling | Crop-mark glyph is sharp at both; not a generic default icon |
| G2 | Hover the tray icon | Tooltip shows the current hotkey |
| G3 | Complete a capture | A small confirmation appears near the selection and disappears on its own in about a second |
| G4 | Try to click the confirmation while it is visible | The click goes to the window *underneath* it |
| G5 | Capture twice quickly | The second confirmation replaces the first; they do not stack |
| G6 | Kill Explorer (`taskkill /f /im explorer.exe`) and let it restart | The tray icon comes back by itself |
| G7 | Tray menu → Quit | Tray icon disappears; no `litecap.exe` in Task Manager; the hotkey no longer does anything |
| G8 | Delete `litecap.exe` and run the verification block in the README | Every check comes back empty |

## H. Permissions and hostile conditions

| # | Do this | Pass |
|---|---|---|
| H1 | Trigger a UAC prompt, then press `Ctrl+Alt+A` while it is up | Nothing captured (expected — the secure desktop is unreadable); no hang, no stuck overlay |
| H2 | Run LiteCap on an account with no admin rights at all | Everything above still works |
| H3 | Capture a window showing DRM-protected video | Region may be black. This is the documented GDI limitation — confirm it fails *gracefully* |
| H4 | Capture with a remote-desktop session attached | Works or fails cleanly; record which |
| H5 | Corrupt the config file (random bytes), then start LiteCap | LiteCap starts, reports which lines it ignored, and the default hotkey still works |

## I. Numbered markers, bent arrows, the backdrop, the pin's close button

Added in 0.9.14. The macOS side has been driven end to end once — markers,
a bent arrow, the backdrop, the colour copy, the pin's close button and the
cancel button — but the overlay itself cannot be photographed (it sits at
screen-saver level, so `screencapture` returns what is *under* it), which
leaves every "does it look right" question below to a person.

| # | Do this | Pass |
|---|---|---|
| I1 | Pick the numbered-marker tool, click three times | Discs reading 1, 2, 3, in the chosen colour, each with the digit centred in it |
| I2 | Undo, then place another | The new one is a 3 again, not a 4 |
| I3 | Place one, then drag it | It moves. There are **no** grips to scale it with |
| I4 | Place ten or more | The disc does not grow when the number reaches two digits, and "10" still fits inside it |
| I5 | Set the colour to white, then to near-black, placing one of each | The digit flips between black and white so it stays readable on both |
| I6 | Place a marker with each of the three sizes | Three clearly different diameters |
| I7 | Draw an arrow, then drag the grip in the middle of its shaft | The shaft bends and passes exactly through the pointer; the head stays at the tip and turns to follow the curve |
| I8 | Drag that middle grip back onto the straight line | The arrow goes straight again |
| I9 | Bend an arrow, then drag one of its ends | The bend is kept and the curve follows the moved end |
| I10 | Bend an arrow, then click on the curve away from the chord | It is selected — the mark is grabbed where it is drawn, not where a straight one would be |
| I11 | Turn on the backdrop button and copy | The pasted image is larger than the crop: padding all round, rounded corners, a soft shadow below |
| I12 | Do the same with the button off | The bare crop, exactly as before |
| I13 | Capture something mostly white, then something mostly dark, with the backdrop on | A light backdrop for the first and a dark one for the second, both keeping a hue from the capture |
| I14 | With the backdrop on, use Save as, Pin, and Send to a device | All three get the same backdrop as Copy |
| I15 | Watch the toolbar while switching the backdrop on and off | The button lights up and goes dark. Nothing on the overlay moves — the crop is unchanged |
| I16 | Turn the backdrop on for a very large capture (a 5K display, full screen) | It completes without a visible stall |
| I17 | Press C over a pixel while framing | The readout gains a tick before the colour value, the overlay leaves about half a second later, and the confirmation names the colour. The clipboard has that value |
| I18 | Open a capture and leave the pointer on a window, without dragging | The magnifier is there, over the highlighted window, with the hint line under the readout. C works from here |
| I19 | Press Shift+C, watch the readout, then press C | The spelling switches between hex and RGB while the overlay stays up; C then copies it in the spelling shown, and ends the capture |
| I19b | After I17, paste, then take an ordinary capture and paste again | The colour first, the image second: nothing overwrote the colour between them |
| I20 | Pin a capture, with the pointer away from it | No close button |
| I21 | Move the pointer onto the pin | A dark disc with a white ✕ appears in its top-left corner, over the image |
| I22 | Move the pointer off again | It disappears |
| I23 | Press the ✕ | The pin closes. It must not move first |
| I24 | Press and drag anywhere else on the pin, including the corner of the button's box outside its circle | The pin moves, and the button travels with it |
| I25 | Zoom a pin down small (wheel, or `-`) | Below roughly 60 units square the button stops appearing; double-click, right-click and `Esc` still close it |
| I26 | Zoom it back up | The button comes back, the same size as before — it does not scale with the pin |
| I27 | Pin two captures, hover each in turn | Only the one under the pointer shows a button |
| I28 | Put something on the clipboard, frame a capture, press the toolbar's ✕ | The overlay closes and the clipboard still holds what it did — no image, no text replaced |
| I29 | Draw several marks, then press ✕ | The same: nothing is written anywhere, including no file |
| I30 | After I28, take a capture normally | It works, and copies — cancelling leaves nothing behind |
| I31 | Look at where ✕ sits | Immediately left of the green ✓, as the last pair in the row, and drawn in red |
| I32 | Aim for ✓ and check what you pressed | The two are adjacent, so confirm the red/green difference is enough to tell them apart at a glance on both a light and a dark screenshot |

## M. macOS

LiteCap.app must be built with `scripts/make-app-bundle.sh`; a bare `cargo build`
binary can never be granted Screen Recording, so testing one proves nothing.

### M0. The disk image

| # | Do this | Pass |
|---|---|---|
| M0.1 | `scripts/make-dmg.sh`, then `hdiutil verify` the result | Checksum valid |
| M0.2 | Double-click the `.dmg` | Mounts and shows `LiteCap.app` beside an `Applications` alias |
| M0.3 | Drag LiteCap onto Applications, eject, launch from `/Applications` | Runs; menu bar icon appears |
| M0.4 | `codesign --verify --verbose=2 /Applications/LiteCap.app` | "valid on disk", "satisfies its Designated Requirement" |
| M0.5 | Look at the window that opens | An installer window: no toolbar or sidebar, LiteCap on the left, an arrow, Applications on the right — **not** a plain file list |
| M0.6 | Check the volume for stray files (`ls -a`) | Only `.background`, `.DS_Store`, `Applications`, `LiteCap.app` |
| M0.7 | Build with `--plain`, or on a machine that denies Finder automation | The image still builds and still works, just without the layout; the script says so |
| M0.8 | Copy the `.dmg` to another Mac **over AirDrop or a download** and open it | With an ad-hoc signature Gatekeeper is *expected* to refuse it. Confirm the refusal is the quarantine one, and that a Developer-ID-signed and notarised build installs cleanly |
| M0.9 | After installing, delete the `.dmg` and eject the volume | No leftover `/Volumes` entry, no background process |
| M0.10 | Look for LiteCap in Launchpad | Absent — expected for `LSUIElement`. It is in Spotlight and in the Applications folder |
| M0.11 | Rebuild with `LITECAP_DOCK_ICON=1` and install | Now present in Launchpad and the Dock |

### M1. Permission and identity

| # | Do this | Pass |
|---|---|---|
| M1.1 | `LiteCap.app/Contents/MacOS/litecap --diagnose` on a machine that has never run it | Reports a bundle identifier, and a capture test that **fails**. Note the warning it prints: run from a terminal the permission line may be the terminal's, not LiteCap's |
| M1.1b | Launch LiteCap.app from Finder (not a terminal) and press the hotkey | This is the only trustworthy check — a terminal lends its own Screen Recording permission to anything it starts |
| M1.2 | `open LiteCap.app`, then press `Ctrl+Alt+A` before granting | A clear message naming System Settings — **not** a black image and not silence |
| M1.3 | Grant Screen Recording, quit and relaunch, capture | Works; `--diagnose` now says granted |
| M1.4 | Check System Settings › Privacy & Security | LiteCap appears under Screen Recording and **nowhere else** — in particular not under Accessibility or Input Monitoring |
| M1.5 | `codesign -d -r- /Applications/LiteCap.app` | Says `certificate leaf = ...`, **not** `cdhash ...`. A cdhash requirement means the next rebuild will revoke the permission |
| M1.5a | Rebuild, reinstall, relaunch, capture | With a signing identity it must **not** ask again. With `--adhoc` it will — that is the difference being tested |
| M1.5b | Deny the permission and capture | An error dialog. **Never** a screenshot showing only the desktop wallpaper — that is the failure this build exists to prevent |
| M1.6 | **The stale-permission path.** Revoke Screen Recording, launch LiteCap, press `Ctrl+Alt+A` | A dialog appears with **Relaunch LiteCap** / **Open System Settings** / **Later** — not a bare "permission denied" |
| M1.7 | Press **Open System Settings** | Lands directly on the Screen & System Audio Recording pane, not the top of Settings |
| M1.8 | Grant the permission, return to the *still running* LiteCap, press `Ctrl+Alt+A` | It fails again — expected, macOS decided at launch — and the dialog offers the relaunch |
| M1.9 | Press **Relaunch LiteCap** | LiteCap quits, comes back on its own, and the next `Ctrl+Alt+A` captures. Exactly one menu bar icon afterwards |
| M1.10 | Press **Later** | The dialog closes, LiteCap stays running, nothing is captured, nothing is written |

### M2. Menu bar and footprint

| # | Do this | Pass |
|---|---|---|
| M2.1 | Launch it | Crop-mark icon in the menu bar, no Dock icon, no window, no app menu |
| M2.2 | Switch the system between Light and Dark appearance | The icon stays legible in both (it is a template image) |
| M2.3 | Leave it idle 10 minutes with Activity Monitor open | CPU at 0.0%; memory flat. AppKit's floor is roughly 60 MB resident — it should not grow from there |
| M2.4 | Activity Monitor › Network, while idle and after captures | LiteCap never appears |
| M2.5 | Launch a second copy of the same bundle | It exits immediately; one menu bar icon; the first still works |
| M2.6 | Menu bar → Quit LiteCap | Icon disappears, no `litecap` process, hotkey dead |

### M3. Hotkey

| # | Do this | Pass |
|---|---|---|
| M3.1 | Press `Ctrl+Alt+A` (Control+Option+A) from Finder, Safari, Terminal, Xcode | Overlay appears in every one |
| M3.2 | Press it while a full-screen app is front | Overlay appears **over** the full-screen app |
| M3.3 | Press it on a second Space | Works there too |
| M3.4 | Hold the keys down for three seconds | Exactly one overlay |
| M3.5 | Press it again while the overlay is already up | Nothing; no second overlay queued |
| M3.6 | Set `hotkey = "Cmd+Shift+5"` (which macOS itself owns) and relaunch | LiteCap explains the conflict and still works from the menu |
| M3.7 | Set `hotkey = "Ctrl+Shift+F9"` and relaunch | New combination works |

### M4. Selection, coordinates and density

Do these on: a single Retina display; a Retina laptop plus a 1x external
display; and an arrangement where the external display is placed **left of**
and **above** the laptop.

| # | Do this | Pass |
|---|---|---|
| M4.1 | `--diagnose` and compare against System Settings › Displays | Unit sizes match the "looks like" resolution; pixel sizes match the real panel; primary is at 0,0 |
| M4.2 | Select a known target on the Retina screen, paste into Preview | Image is **twice** the selected size in pixels and pin sharp — not a soft 1x capture |
| M4.3 | Same on the 1x display | Image is exactly the selected size |
| M4.4 | Drag a selection **across** the boundary between the two | Both halves present, correctly joined; the whole image is at the higher density; no seam offset |
| M4.5 | Select on the display placed left of / above the primary | Correct pixels, not a region from the other screen |
| M4.6 | Drag right-to-left and bottom-to-top | Same rectangle either way |
| M4.7 | Watch the size readout while dragging | Matches the selection in points; the pasted pixel size is that times the density |
| M4.8 | Move the menu bar to the other display (Settings › Displays › Arrange), then capture | Coordinates still correct — this changes the origin of the whole space |
| M4.9 | Unplug a display while LiteCap is running, then capture | No crash; remaining screen works |

### M5. Clipboard, cancel and save

| # | Do this | Pass |
|---|---|---|
| M5.1 | Capture, paste into Preview (⌘N), Notes, Pages, Figma, a Chrome text box | Correct image in all |
| M5.2 | Put known text on the clipboard, press `Ctrl+Alt+A`, then Esc | Clipboard still holds the text |
| M5.3 | Press `Ctrl+Alt+A` then click without dragging | Cancels; clipboard untouched |
| M5.4 | Take ten captures, then look for files | Nothing in `~/Desktop`, `~/Pictures`, `$TMPDIR`, `~/Library/Caches`, `~/Library/Application Support` |
| M5.5 | Press `Ctrl+Alt+A`, then `⌘S`, drag, release | Badge showed "Save as…" before release; the panel opens; the clipboard also has the image |
| M5.6 | Same with `Ctrl+S` instead of `⌘S` | Same behaviour |
| M5.7 | Cancel the save panel | No file written; clipboard copy stands |
| M5.8 | Save with a Chinese or emoji filename | Written correctly and opens in Preview |
| M5.9 | Check the suggested filename against the menu bar clock | Matches local time, not UTC |

A practical way to run M5.4:

```bash
before=$(mktemp); after=$(mktemp)
find ~/Desktop ~/Pictures "$TMPDIR" ~/Library/Caches -type f 2>/dev/null | sort > "$before"
# ... take ten captures, cancel a few ...
find ~/Desktop ~/Pictures "$TMPDIR" ~/Library/Caches -type f 2>/dev/null | sort > "$after"
comm -13 "$before" "$after"
```

### M6. Overlay behaviour and the confirmation

| # | Do this | Pass |
|---|---|---|
| M6.1 | Open the overlay | Crosshair cursor; the un-selected area is dimmed; the hint line appears once, on the primary screen only |
| M6.2 | With the overlay up, press ⌘Tab or ⌘Q | Ignored — the overlay is modal and does not leak keystrokes to other apps |
| M6.3 | Complete a capture | A rounded confirmation appears near the selection and disappears on its own in about a second |
| M6.4 | Click where the confirmation is while it is visible | The click reaches the window underneath it |
| M6.5 | Capture twice quickly | The second confirmation replaces the first; they do not stack |
| M6.6 | Capture a window playing DRM-protected video | Black region, no crash — macOS refuses this at the compositor |
| M6.7 | Start a screen-sharing or recording session, then capture | Works or fails cleanly; record which |
| M6.8 | Complete a capture, then click and type in whatever app you were in before | The click and the keystrokes land there: no dimming left on screen, no beep, and the front app is the one you started from |
| M6.9 | With the overlay up, press the capture shortcut again | The capture is cancelled and the screen comes back; nothing is copied |

`dismiss_probe` covers M6.8 without hands: it commits a capture and then asks
the *window server* — not AppKit — whether anything of ours the size of a
screen is still being shown, which is the check that AppKit's own `isVisible`
was not able to make.

```text
cargo build --release --example dismiss_probe
cp target/release/examples/dismiss_probe target/release/LiteCap.app/Contents/MacOS/
codesign --force --sign "LiteCap Local Signing" target/release/LiteCap.app
target/release/LiteCap.app/Contents/MacOS/dismiss_probe --real
```

## W. Snapping to a window (macOS)

| # | Do this | Pass |
|---|---|---|
| W1.1 | Press the shortcut and hover a window | The whole window is undimmed, with its size in the badge; the magnifier is gone |
| W1.2 | Click it | The editor opens with the crop on the whole window |
| W1.3 | Hover where two windows overlap | The one in front is offered |
| W1.4 | Hover the desktop wallpaper | Nothing is highlighted; a click there cancels, as it always did |
| W1.5 | Drag a region that starts over a window | The highlight disappears as soon as the drag is real; the drag is what is captured |
| W1.6 | Press, then release without moving, over a window | The window is captured — a click is a click even with a pixel of jitter |
| W1.7 | Hover the Dock, the menu bar, a menu-bar status item | Nothing is offered — documented; the Dock's window covers the whole screen |
| W1.8 | Hover LiteCap's own overlay after opening it | The whole screen is **never** offered; LiteCap's windows are excluded by process |
| W1.9 | Hover a window that hangs off the edge of a display | Only the part on screen is offered |
| W1.10 | Multi-monitor: hover a window on the secondary display | Offered in that display's coordinates, and the capture is the right pixels |
| W1.11 | LiteCap to a window, then drag a crop grip | The crop adjusts normally; snapping does not lock it |
| W1.12 | LiteCap to a window on a Retina display, paste | Full resolution, same as a hand-drawn region |
| W1.13 | `litecap --diagnose` | "Windows offered for snapping: N" is a plausible count |
| W1.14 | Check System Settings › Privacy › Accessibility | LiteCap is **not** in the list, and never asks to be |
| W1.15 | Hover a window, press `Esc` | Nothing is captured and nothing is written |

## N. The annotation editor (macOS)

Run `overlay_probe` first (see the README): it drives select → pick tool →
draw → commit with synthetic events, so if it fails, none of the rows below
will pass either and the fault is not in your clicking.

### N0. The magnifier

| # | Do this | Pass |
|---|---|---|
| N0.0 | Press the hotkey and watch the moment the overlay appears | The picture freezes with **no flash**. A black blink before the frozen frame means the view was composited before it was painted |
| N0.1 | Press the hotkey and move the pointer without pressing | A magnifier follows it immediately — not stuck in a corner until the first move |
| N0.2 | Look at what it shows | The frozen frame at 8x, a crosshair, a box around the exact pixel under the pointer, and a readout with the coordinates and the colour |
| N0.3 | Compare the readout against a known pixel | Coordinates match the desktop position; the colour swatch and hex match what is on screen |
| N0.4 | Move the pointer to the right edge of a screen | The magnifier flips to the left of the pointer instead of running off |
| N0.5 | Move it to the bottom edge, then into the corner | Flips up, then both ways; never leaves the screen |
| N0.6 | Move it onto a second display | Follows across; still fully visible |
| N0.7 | Drag a selection and watch the frame rate | Tracking stays smooth — only the area around the pointer and the selection repaints, not the whole screen |
| N0.8 | Release the drag | The magnifier disappears and leaves no trace behind it |
| N0.9 | Move the pointer quickly in circles, both before and during a drag | It follows cleanly — **no smear or trail** left behind it. This is a motion artefact: a still screenshot of the overlay will not show it, so it has to be watched live |
| N0.10 | After releasing, drag one of the crop's grips | The magnifier comes back for the duration of the drag, so the edge can be placed exactly |
| N0.11 | Drag inside the crop to move it, and draw with a tool | No magnifier — it would sit on top of the work |

### N1. Handover from selection

| # | Do this | Pass |
|---|---|---|
| N1.1 | Drag a selection and release | The crop **stays**; grips appear on its edges and corners; the tool row appears below it |
| N1.1b | Look at the tool row before touching anything | **No tool, no colour and no weight is highlighted**, and there is no second row. Dragging inside the crop moves it rather than drawing |
| N1.2 | Release near the bottom of the screen | The toolbar flips to *above* the crop instead of falling off |
| N1.3 | Release a crop that fills the whole screen | The toolbar is still fully visible |
| N1.4 | Release, then press `Esc` | Nothing copied, nothing written; the clipboard still holds what it did |
| N1.5 | Release, then press `Return` | Copied, overlay closes, confirmation appears |
| N1.6 | Release, then double-click inside the crop | Same as `Return` |

### N2. Adjusting the crop

| # | Do this | Pass |
|---|---|---|
| N2.1 | Drag each of the eight grips | Only the edges that grip owns move |
| N2.2 | Drag a grip past the opposite edge | The crop flips rather than collapsing or inverting |
| N2.3 | Drag a grip off the screen | Clamped to the desktop, never smaller than a few points |
| N2.4 | With no tool selected, drag inside the crop | The crop moves; nothing is drawn |
| N2.5 | Draw a shape, then move and resize the crop | The shape stays over the same screen content, not glued to the crop corner |

### N3. The tools

| # | Do this | Pass |
|---|---|---|
| N3.0 | Look at the tool row | Each icon is recognisable without a label: a square, a circle, an arrow with a solid head, a **pencil**, a checkerboard, a T, a curved undo arrow, a download tray, a tick |
| N3.1 | Click any drawing tool | A second row appears underneath with eight colours and three weights; the toolbar re-places itself and stays on screen |
| N3.2 | Click the mosaic tool | The second row shows **sizes only** — no colours, since the mosaic has none |
| N3.3 | Click the text tool | The second row shows colours and three **font sizes** (small/medium/large A) |
| N3.4 | Draw a rectangle, ellipse, arrow and pen stroke | Each appears while dragging, in the selected colour and weight |
| N3.5 | Change colour and weight, draw again | Only the new shape changes; earlier ones keep their own style |
| N3.6 | Press the active tool again | The second row closes, nothing is armed, and dragging inside moves the crop |
| N3.7 | Click in the gap between the two rows | The click reaches the canvas underneath — the gap is not part of the toolbar |
| N3.8 | Start a shape and drag outside the crop | The stroke is clamped to the crop, never spills over the dimmed area |
| N3.9 | Click a tool and click once without dragging | Nothing is added |
| N3.10 | Brush the mosaic over some text | It becomes unreadable; the block size follows the chosen size |
| N3.11 | Brush the same area twice | It does not get darker or more scrambled the second time |
| N3.12 | Undo repeatedly (`⌘Z` and the ↶ button) | Shapes disappear newest-first; undoing past the start does nothing |
| N3.13 | Undo, then draw something new | Redo is no longer available, as in any editor |
| N3.14 | Fill the crop with 50+ pen strokes | Dragging stays smooth |

### N3b. Moving and editing a mark that is already drawn

| # | Do this | Pass |
|---|---|---|
| N3b.1 | Draw a rectangle and, **without touching the toolbar**, drag its edge | It follows the pointer; no second rectangle appears |
| N3b.2 | Hover a mark's edge, then hover empty canvas | Open hand over the mark, crosshair elsewhere |
| N3b.3 | Press *inside* an empty rectangle and drag | The crop moves, not the rectangle — you can see through it, so it is not there |
| N3b.4 | With the text tool selected, drag an existing mark | The mark moves; no text field opens |
| N3b.5 | Move a mark, then `⌘Z` | The mark goes back where it was and is **not** deleted; `⇧⌘Z` moves it again |
| N3b.6 | Draw two shapes, move the first, then `⌘Z` twice | Undoes the move, then removes the second shape — in that order |
| N3b.7 | Drag a mark hard against the edge of the crop | It stops at the edge, keeping its size; nothing is squashed or clipped away |
| N3b.8 | Drag a pen squiggle by one of its strokes | The whole squiggle moves rigidly |
| N3b.9 | Drag a label by its middle, and by a letter | Both grab it: text covers what is under it |
| N3b.10 | Drag a mosaic stroke off what it was covering | The pixels underneath come back — expected, and `⌘Z` puts the stroke back |
| N3b.11 | Move a mark, then commit with `Return` | The exported image has the mark where you left it |
| N3b.12 | Move a mark, then resize the crop | The mark stays on the same screen pixels; only the crop changes |
| N3b.13 | Press clear of every mark with a tool selected | Draws, as it always did |
| N3b.14 | Double-click a label | It re-opens with the old wording selected, in its own colour and size, and the finished label is not also drawn underneath |
| N3b.15 | Retype and click away | The label reads the new text, in the same place; there is only one of it |
| N3b.16 | `⌘Z` after an edit, then `⇧⌘Z` | The old wording comes back, then the new one |
| N3b.17 | Double-click a label and press `Esc` | The field closes, the label is unchanged **and still visible** |
| N3b.18 | Double-click a label, select all, delete, click away | The label is left alone — a mark is removed with undo, not by emptying it |
| N3b.19 | Double-click empty canvas inside the crop | Still finishes the capture |
| N3b.20 | Double-click a label with a Chinese input method active | The composition behaves as anywhere else; the first `Return` confirms the candidate |

### N3c. Resizing a mark

| # | Do this | Pass |
|---|---|---|
| N3c.1 | Draw a rectangle | Eight small white square grips appear on it straight away, clearly not the crop's round green ones |
| N3c.2 | Drag a corner grip | Size *and* proportions change; the opposite corner does not move |
| N3c.3 | Drag an edge grip well off-axis | Only that edge moves; the other dimension is untouched |
| N3c.4 | Hover a corner grip, a side grip and a top grip | Diagonal, left-right and up-down resize cursors (macOS 15+; a crosshair on older systems) |
| N3c.5 | Drag a grip through the mark to the other side | It flips instead of inverting, and never collapses to nothing |
| N3c.6 | Resize, then `⌘Z`, then `⇧⌘Z` | The mark's old shape comes back, then the new one; the mark is never deleted |
| N3c.7 | Draw an arrow | Two grips, one at each end; dragging one moves that end alone |
| N3c.8 | Draw a pen squiggle and stretch it by a corner | The whole squiggle scales and keeps its shape; the line keeps its weight |
| N3c.9 | Stretch a mosaic stroke | The covered area scales; the blocks stay the size they were drawn |
| N3c.10 | Look at a label | No grips — documented: a label's size is its font size |
| N3c.11 | Draw a mark against the crop's edge, then drag the grip that sits on the crop's own grip | The mark resizes; the crop is left alone |
| N3c.12 | Drag a grip far outside the crop | The mark's edge stops on the crop's edge |
| N3c.13 | Press well away from the mark | The grips disappear |
| N3c.14 | Undo the selected mark away | Its grips go with it; nothing is left floating |
| N3c.15 | Resize a mark, then commit | The exported image has the mark at its new size |
| N3c.16 | Draw a small mark (a few points across) and try to move it | Expected: the grips cover most of it, so it resizes instead — undo and draw it larger |

### N4. Text and input methods

| # | Do this | Pass |
|---|---|---|
| N4.1 | Pick T, click in the crop, type ASCII, press `Return` | The text is committed in the selected colour and size |
| N4.2 | Same, but press `Esc` | Nothing is added |
| N4.3 | Click in the crop, type nothing, press `Return` | Nothing is added |
| N4.4 | Switch to a Chinese/Japanese/Korean input method and type | The candidate window appears and works normally |
| N4.5 | While candidates are showing, press `Return` | It **confirms the candidate** — it must not commit the capture |
| N4.6 | After confirming, press `Return` again | *Now* the text is committed |
| N4.7 | With a field open, click elsewhere in the crop | What was typed is kept |

### N5. What comes out

| # | Do this | Pass |
|---|---|---|
| N5.1 | Annotate, commit, paste into Preview | The pasted image matches what the overlay showed, pixel for pixel in position |
| N5.2 | Do it on a Retina display | The image is twice the crop's size in points, and the annotations are crisp, not doubled |
| N5.3 | Annotate, then ⤓ / `⌘S` | Save panel opens; the saved PNG matches the clipboard copy |
| N5.4 | Annotate, then `Esc` | Nothing written anywhere; check `$TMPDIR` and the clipboard |
| N5.5 | Commit a crop spanning two displays of different density | Annotations are continuous across the seam, at the higher density |

## U. Updates and languages (macOS)

Building with an update feed: see the README. A build without one must show the
menu item and say it cannot check — that is row U1.1.

| # | Do this | Pass |
|---|---|---|
| U1.1 | On a build with no feed, choose Check for Updates | Says this build has no update feed. **No network request is made** — confirm with Little Snitch or `nettop` |
| U1.2 | Watch the network while LiteCap runs, captures and quits, without touching the menu | LiteCap never appears. Not at launch, not on a timer |
| U1.3 | Publish a manifest for the *same* version, then check | "LiteCap is up to date" |
| U1.4 | Publish a newer version and check | Offers it, with the notes from the manifest |
| U1.5 | Accept it | Downloads, replaces the app, relaunches into the new version; one copy in /Applications afterwards |
| U1.6 | Grant Screen Recording, then update, then capture | Still permitted — the identity check kept the same certificate |
| U1.7 | **Edit the manifest after signing** and check | Refused: "not signed by this application's key". This is the one that matters |
| U1.8 | Corrupt the `.dmg` on the server, leaving the manifest signed and untouched | Refused at the checksum, before anything is installed |
| U1.9 | Sign a manifest with a *different* key | Refused |
| U1.10 | Point the manifest at an `http://` URL | Refused as malformed |
| U1.11 | Serve a disk image whose LiteCap.app is signed by another certificate | Refused before the swap; the installed copy is untouched |
| U1.12 | Take the network away mid-download | Fails with a message; the installed copy is untouched |
| U2.1 | Set the system language to each of the 19 and launch | Menu, hint line, confirmations and dialogs are all in that language |
| U2.2 | Set `language = "ja"` in the config with the system in English | Japanese wins |
| U2.3 | Set `language = "klingon"` | Warned on startup, falls back to the system |
| U2.4 | Set the system to a language LiteCap does not have | English |
| U2.5 | In Arabic, check the overlay and menu | Text renders correctly; the icon toolbar stays left-to-right (documented) |
| U3.1 | Look at LiteCap.app in Finder, at icon and list size | The crop-mark icon, sharp at both |
| U3.2 | Look at it in the DMG window and in the app switcher | Same icon, no generic placeholder |

## S. Settings (macOS)

The settings window is the only part of LiteCap that writes a file, and the only
place a wrong result is invisible until the next time the user reaches for the
shortcut. Every row here ends by *pressing the shortcut*, not by reading the
window.

| # | Do this | Pass |
|---|---|---|
| S1.1 | With no config file anywhere, open Settings and close it without touching anything | Still no file: `litecap --config-path` says none, `ls ~/.config/LiteCap` is empty |
| S1.2 | Change the shortcut to `⌘⇧5`, press Done, then press `⌘⇧5` | The overlay opens. `~/.config/LiteCap/litecap.toml` now exists and reads `hotkey = "Win+Shift+5"` |
| S1.3 | Press the *old* shortcut | Nothing happens — the old registration was handed back, not merely forgotten |
| S1.4 | Quit LiteCap, launch it again, press the new shortcut | Works from a cold start: the file was read, not just held in memory |
| S1.5 | Open Settings and press the *current* shortcut to re-record it | Accepted, not reported as taken — LiteCap released its own claim while the window is open |
| S1.6 | Click Record and press a bare letter | Refused with the "needs a modifier" line; the recorder keeps waiting |
| S1.7 | Click Record and press `F13` | Accepted: function keys need no modifier |
| S1.8 | Click Record and press a combination another app owns (`⌘⇧4` with the system shortcut enabled) | "Another application already uses that combination"; the old shortcut still works after Done |
| S1.9 | Click Record and press `Esc` | Recording stops, the button shows the unchanged shortcut |
| S1.10 | Click Record and press only `⇧`, holding it | Nothing is recorded; it keeps waiting |
| S1.11 | Click Record, then click Done without pressing anything | The shortcut is unchanged |
| S2.1 | Change the language to Japanese | The window relabels itself immediately, and so does the menu bar menu |
| S2.2 | Look at the menu bar icon's position after a language change | It has not moved to the end of the menu bar |
| S2.3 | Hover the menu bar icon after changing the shortcut | The tooltip names the new shortcut |
| S3.1 | Set dimming to 0%, capture | The un-selected area is not darkened |
| S3.2 | Turn the confirmation off, capture | No note appears; the clipboard still has the image |
| S4.1 | Close the window with the red button instead of Done | The window closes and the menu bar still responds — the modal loop ended |
| S4.2 | Press `Esc` with nothing being recorded | Closes the window |
| S4.3 | With a portable `litecap.toml` next to the binary, change a setting | The portable file is updated; no per-user file is created |
| S4.4 | Make `~/.config` read-only, then change a setting | Says it could not save; the setting still applies to the running app |
| S4.5 | Delete `~/.config/LiteCap/litecap.toml` and relaunch | Back to `Ctrl+Alt+A` and English defaults, with nothing left behind |

## D. Sending to another device (macOS)

The feature that opens a socket. Every row that says "nothing is listening"
matters more than the ones that say it works.

| # | Do this | Pass |
|---|---|---|
| D0.1 | With delivery off (the default), look at the editor toolbar | No ⤒ button; the toolbar is exactly as it was |
| D0.2 | With delivery off, run `lsof -nP -iTCP -sTCP:LISTEN -a -p $(pgrep -x litecap)` while capturing, editing, saving | **Nothing listening, ever** |
| D0.3 | Turn delivery on in Settings, then off again, and capture | The button appears, then goes; still nothing listening |
| D1.1 | Turn it on, capture, press ⤒ | The panel opens with a QR code, a link, the countdown and the "not encrypted" line |
| D1.2 | Scan the QR with an iPhone and an Android phone | The browser opens one page **with the picture actually visible** — not a blank frame — and press-and-hold saves it |
| D1.2a | Load the link in a real browser (or `chrome --headless --screenshot`) and look at the result | The image renders. `curl` is not enough: it fetches paths you type, and the bug that shipped was the path the *page* points at |
| D1.3 | While the panel is open, `lsof` as in D0.2 | Exactly one listening socket, on the port in the link |
| D1.4 | Watch the panel after the phone loads it | "Delivered"; a second load says ×2 |
| D1.5 | Press Stop, then reload on the phone | The page fails to load; `lsof` shows nothing listening |
| D1.6 | Open the panel, wait two minutes without touching it | "The link has closed", the QR disappears, Copy link greys out, and the port is gone |
| D1.7 | Press Copy link, paste into a browser on another computer | Same page, same image — a laptop with no camera can still receive |
| D1.8 | Close the panel with the red button | Same as Stop: socket closed |
| D1.9 | Ask a second device for a wrong token (`…/s/wrong`) | 404, and after ~20 such requests the offer stops answering at all |
| D1.9a | Reload the page on the phone ten times | Still works — a browser asks for `/favicon.ico` every time and that must not count as guessing |
| D1.10 | Capture, press ⤒, then paste in another app | The clipboard already has the image — delivery never delays the copy |
| D1.11 | Turn off Wi-Fi, capture, press ⤒ | The panel says LiteCap is not on a network it can serve on; AirDrop still works |
| D1.12 | Press AirDrop… and send to another Mac/iPhone | The system AirDrop sheet appears; the image arrives |
| D1.13 | Check `~/.config/LiteCap` and `~/Library` after several deliveries | Only `litecap.toml`; no keys, no device list, no history, no temp image |
| D1.14 | Send a capture whose file name contains `<script>` (rename impossible — check the page source instead) | The page escapes it; no markup is injected |
| D1.15 | Look at the page source on the phone | No external resource of any kind, no script tag |
| D1.16 | On a network with client isolation (guest Wi-Fi) | The phone cannot load it — expected and documented; AirDrop is the way out |

## P. The permission prompt, on a machine that has never granted it (macOS)

Reproducible on any machine now that the bundle identifier is real:

```sh
tccutil reset ScreenCapture me.fanyang.snap
```

Then quit and relaunch LiteCap — the grant is decided at launch, so a reset only
takes effect in a new process.

| # | Do this | Pass |
|---|---|---|
| P1.1 | Reset as above, relaunch, press the capture shortcut | macOS's own prompt appears **unobstructed**, and LiteCap shows only a small toast at the bottom. LiteCap must *not* put a modal on top of the system prompt: they ask for the same thing and one hides the other |
| P1.2 | Answer the system prompt by pressing **its own** "Open System Settings" button | Settings opens on the right pane **with LiteCap in the list**. This is the row that matters: TCC lists an app only once its prompt has been answered, so any route that reaches Settings without answering shows a list with no LiteCap in it and no way to add one |
| P1.2a | Instead, dismiss the prompt without answering and open Settings by hand | LiteCap is **absent** from the list — the failure a real user reported. Reset and try again; it is recoverable, but only by answering the prompt |
| P1.3 | Without relaunching, press the shortcut again | Now LiteCap shows its full dialog, and **Relaunch** is offered — the grant does not apply to a process that was already running |
| P1.4 | Press Relaunch | LiteCap restarts and the next capture works |
| P1.5 | Reset, relaunch, and press "Deny" on the system prompt, then press the shortcut again | LiteCap's dialog explains and offers Open Settings |
| P1.6 | Check that the first failure is never silent | The toast appears even though the dialog does not |

## R. Resource use over a long session (macOS)

LiteCap is a menu bar app: it is running when the user is not thinking about it,
and a per-capture leak is invisible until the machine is swapping. These rows
exist because a leak of exactly this kind shipped once — 24 captures, 2.1 GB.

| # | Do this | Pass |
|---|---|---|
| R1.1 | `footprint -p $(pgrep -x litecap)` right after launch | Tens of MB, not hundreds |
| R1.2 | Take 25 captures, cancelling each with `Esc`, then measure again | Flat after the first few. It should settle around 100 MB and stay there — **not** climb by tens of MB per capture |
| R1.3 | Look at the `CoreAnimation` line in that output | A fixed small number of regions that does not grow with the number of captures. One region per capture is the signature of the overlay windows leaking |
| R1.4 | Repeat with a capture that is committed (`Return`) rather than cancelled | Same |
| R1.5 | Repeat with the annotation editor used heavily — several marks, text, mosaic | Same; the marks are freed with the session |
| R1.6 | Plug in or unplug a display, then capture twice and measure | One rebuild of the overlay windows, then flat again |
| R1.7 | Open and close the send panel ten times | No growth, and no listening socket left behind |
| R1.8 | Leave LiteCap running overnight without using it | Unchanged: an idle LiteCap does no work |

## Recording results

For a release, note the OS build, GPU, monitor layout and scaling of each
machine tested, plus any row that failed. Paste the `--diagnose` output next to
the results: it is the fastest way to tell later whether a failure was about
the arrangement or about the code. Rows B3, H3, H4, M6.6 and M6.7 are expected
to vary by hardware — record the outcome rather than treating a variation as a
defect.
