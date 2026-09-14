# Architecture

LiteCap has one job: turn a keypress into a rectangle on the clipboard, reliably,
on any monitor arrangement, without leaving anything behind. Every decision
below is downstream of that sentence.

## Shape

```
litecap-app        binary. CLI flags, config loading, menu/hotkey event handling,
                the capture flow. Knows nothing about Win32 or AppKit.
      |
      v
litecap-platform   one trait (`Backend`) + one implementation per OS.
                windows/  capture / overlay / hotkey+tray / clipboard / save
                macos/    the same seams, plus coords and permission
                Everything `unsafe` in the project lives here.
      |
      v
litecap-core       pure logic. `#![forbid(unsafe_code)]`, no I/O, no OS calls.
                Geometry, the selection state machine, frames, pixel buffers,
                DIB/PNG encoding, config parsing, the tray glyph.
```

The dependency arrow only points down. `litecap-core` does not know a Backend
exists; `litecap-platform` does not know what a capture *flow* is; `litecap-app`
cannot make a Win32 call even by accident.

### Why this split and not two crates

The point of the boundary is not tidiness, it is testability. Screenshot tools
fail in three places: coordinates on mixed-DPI multi-monitor setups, the
clipboard byte layout, and the drag state machine. All three are pure functions
of their inputs. Pushing them into `litecap-core` means they are covered by tests
that run on a Mac, a Linux CI box, or a Windows laptop, and the Windows layer
shrinks to "translate messages, blit pixels" — code that is short enough to
review by eye.

## The coordinate contract

**Every coordinate in LiteCap is a desktop unit, with the origin at the top-left
of the primary monitor.** A display to the left has negative x. There is no
second coordinate type anywhere in the shared code, because mixing two of them
is the root cause of almost every DPI bug in screenshot tools.

What a "unit" is, each platform states once:

* **Windows** — one physical pixel. Enforced by a single call at startup,
  `SetProcessDpiAwarenessContext(PER_MONITOR_AWARE_V2)`, made before any window
  exists. From that moment Win32 reports physical pixels for monitor
  rectangles, cursor positions and window geometry, so no scaling arithmetic is
  needed at all. It is declared at runtime rather than in an application
  manifest so the build needs no resource compiler and no `build.rs`.
* **macOS** — one point in the global display space. AppKit lays displays out
  in points, and a Retina display simply has more pixels per point.

Two *different* scales are then carried per monitor, and keeping them apart is
the whole trick:

| | `scale_percent` | `pixel_scale_percent` |
|---|---|---|
| means | how large to draw text | captured pixels per desktop unit |
| Windows | the monitor's DPI scale (125, 150, …) | always 100 |
| macOS | the backing scale factor (100 or 200) | the backing scale factor |

Selection math uses neither. Only `snap_core::frame` converts units to pixels.

### The one macOS adapter

AppKit's origin is at the **bottom-left** of the screen holding the menu bar,
with y growing upward. `macos/coords.rs` is the only place that flips it, in
two functions plus a per-view variant, and the flip needs exactly one number:
the height of the primary screen. Getting it wrong is silent — captures land
on the wrong part of the screen only once a second display is attached — so
every direction is unit-tested, including the round trip and a display placed
above the primary.

## Frames: one tile per monitor

A capture is a `Frame`, and a frame is a list of tiles — one per monitor, each
at that monitor's own pixel density.

Windows produces exactly one tile covering everything, because per-monitor-v2
awareness makes the whole virtual desktop a single uniform pixel grid. macOS
cannot: a Retina laptop next to a 1x monitor has no single grid to capture
into. The first version of this code assumed Windows' shape, and the macOS port
is what exposed it — `Frame` is the fix, and it improved Windows too by making
the unit-to-pixel conversion explicit and testable instead of implicit.

`Frame::crop` is therefore the only place in LiteCap that turns desktop units into
pixels, and it has two jobs:

* a selection inside one monitor is copied at that monitor's native
  resolution, so a Retina capture stays a Retina capture;
* a selection spanning monitors of different densities is rendered at the
  *highest* density involved, rather than throwing the sharp half away to match
  the blurry one.

Gaps — which a stepped macOS display arrangement really can produce — come back
opaque black rather than shrinking the image or failing.

## Capture

**Windows: GDI, not DXGI.** `BitBlt` from the desktop DC into a top-down 32bpp
DIB section covering the whole virtual desktop, with `CAPTUREBLT` so layered
windows are included. DXGI Desktop Duplication produces better results for
hardware-composited content and is the right answer for a *recorder*; for a
still frame it brings a COM/Direct3D dependency, per-adapter enumeration,
device-lost recovery, mode-change handling, and a second code path for the
monitors an adapter does not own. That is a lot of failure surface for one
frame. The cost — protected video surfaces come back black — is documented in
the README rather than hidden.

**macOS: ScreenCaptureKit, with a fallback.** `SCScreenshotManager` is the only
supported way to read the screen on modern macOS, and it is asynchronous. LiteCap
waits for the completion handler by pumping the main run loop in short slices
rather than blocking on a semaphore: a plain blocking wait would stop the main
thread servicing its own queue, which is exactly what some of these callbacks
need in order to arrive. The deprecated `CGDisplayCreateImage` is kept as a
fallback for when ScreenCaptureKit refuses — a safety net, not the plan.

Both platforms decode into the same layout by drawing through a bitmap whose
format LiteCap chooses (`BGRA`, alpha ignored), so no code downstream has to know
what the compositor happened to hand back.

The capture happens **before** the overlay window is created. That is what
makes the overlay feel instant, and it is also the only way to guarantee the
overlay itself never appears in the screenshot.

## Overlay

The two platforms make **opposite** choices here, for the same reason: put the
window where the pixels are uniform.

**Windows: one window across the whole desktop.** A single
`WS_POPUP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW` window spanning the virtual
desktop. A drag from one screen to another is then just arithmetic, with no
hand-off and no cross-window capture juggling — which works because the whole
desktop is one pixel grid.

Painting is composited into a back buffer and only the dirty region is blitted,
so dragging on a 4K desktop does not repaint 8 megapixels per mouse move. The
dimmed backdrop is a 1×1 black bitmap stretched under `AlphaBlend`, which
avoids allocating a second full-desktop buffer purely to hold a darker copy.

**macOS: one window per screen.** An `NSWindow` has a single backing scale
factor, so a window straddling a Retina and a 1x display would draw one of them
at the wrong resolution. Cross-screen dragging still needs no hand-off: AppKit
keeps delivering drag events to the window that received the mouse-down, and
every location is converted to global desktop units before anything looks at
it. The windows sit at `NSScreenSaverWindowLevel` and join every Space, so the
overlay appears over full-screen apps too.

The overlay runs its own modal loop on both platforms — a nested `GetMessage`
loop on Windows, `nextEventMatchingMask` on macOS — and both intercept the
events they own and pass everything else through, so the rest of the system
keeps working while the overlay is up.

What the overlay does *not* do is decide anything. Press, move, release, cancel
and the minimum-drag rule all live in `snap_core::selection`, which has no
Windows types in it and is tested exhaustively.

Two deliberate behaviours worth naming:

* **A stray click cancels.** A drag under 4 px in either axis is treated as a
  mis-click, not a 1-pixel screenshot. Silently replacing someone's clipboard
  is worse than doing nothing.
* **Losing focus cancels.** If UAC, a lock screen, or `Win+D` takes the
  foreground, the overlay leaves rather than stranding a full-screen top-most
  window over the desktop.

## The editor

Releasing the drag used to finish the capture. It now hands over to an editing
phase: the crop stays, resize grips and a toolbar appear, and the user draws on
the frozen frame until they commit. That is a real cost to the original pitch —
"capture, copy, continue" gains one keystroke — and it was taken deliberately,
because an annotation toolbar has to have something that means *done*.

The split follows the same rule as the rest of the program: everything that can
be decided without pixels is decided in `litecap-core`.

* `annotate` — the shapes, the palette, stroke weights, and the undo stack.
  Shapes are stored in **desktop units**, so a 4-point arrow is 4 points thick
  on every display and is rasterised at the output density only at export; and
  in **absolute** coordinates, so resizing the crop afterwards leaves the
  annotations where the user put them on screen rather than sliding them
  around with the crop rectangle.
* `editor` — press, move, release, keys and toolbar presses as a state machine.
  The fiddly parts live here and are tested rather than clicked: grips that
  flip through their own edges, strokes clamped inside the crop, a bare click
  that must not leave an invisible zero-size rectangle behind, and pressing the
  active tool again to get back to moving the crop.
* `toolbar` — layout, placement and hit-testing. The toolbar is drawn by LiteCap
  rather than assembled from native controls, because it floats over a
  full-screen overlay and follows the selection; that makes its geometry pure
  data, including the rule that it flips above the crop near the bottom of the
  screen and never lands off-screen.
* `image::pixelated` — the mosaic. Whole-image rather than per-stroke, so the
  renderer builds it once and clips it to whatever was brushed; and a mean per
  block, so brushing the same spot twice cannot keep darkening it.

Only two things are left to the platform: pixels, and text entry.

**Pixels.** `macos/render.rs` draws the preview and the exported file with the
same functions and a different transform, so what the user saw and what landed
on the clipboard cannot drift apart. Its tests render a document twice — with
and without the annotations — and assert on which pixels moved, which catches a
shape drawn in the wrong place or a filled rectangle where an outline was
meant.

**Text.** A real `NSTextView` is put on the overlay rather than LiteCap collecting
keystrokes, because that is the only way input methods work: typing Chinese
means a composition buffer, a candidate window and a marked-text range, all of
which AppKit already implements. The one rule the overlay must respect is that
while the field has marked text, Return belongs to the input method — it
confirms a candidate — so it cannot mean "finish the capture" until the
composition is over.

## Clipboard: two formats, chosen for compatibility

Windows:

* `CF_DIB` as a **24-bit** bottom-up DIB. A 32-bit `BI_RGB` DIB has an
  undefined alpha byte that Office and older Win32 editors render as a fully
  transparent rectangle. Screenshots have no transparency worth preserving, so
  the format that pastes correctly everywhere wins.
* A registered `PNG` format, which browsers, Chromium-based apps and design
  tools prefer.

macOS: `NSPasteboardTypePNG` first, then `NSPasteboardTypeTIFF` for apps still
written to the older AppKit contract. Declaring both, in that order, is what
lets each app pick the one it understands.

The byte layout of both — header fields, row order, stride padding — is built
and unit-tested in `litecap-core`, because "it pastes as garbage in one app" is
the kind of bug that is otherwise only found by a user.

## The global hotkey, and the permission it does not ask for

Windows: `RegisterHotKey` with `MOD_NOREPEAT`, so leaning on the keys cannot
queue a burst of captures.

macOS: Carbon's `RegisterEventHotKey`. The API is old, and it is chosen
deliberately over the modern alternatives. An `NSEvent` global monitor or a
`CGEventTap` both require **Accessibility** access — permission to observe
every keystroke the user types in every application — while
`RegisterEventHotKey` asks the window server to notify the app about one
specific combination and needs no permission at all. For a tool whose pitch is
"minimal permissions", that is not a close call.

## Threading and re-entrancy

Everything runs on the process's main thread. Callbacks never call the
application's handler: a window procedure, a menu action and the Carbon hotkey
handler all just push an `Event` onto a queue, and the event loop drains it
afterwards. That is what makes it safe for a handler to open the overlay's own
modal loop — a pattern that would otherwise mean re-entering a window procedure
or nesting inside AppKit's menu tracking session.

Hotkey presses that arrive while the overlay is up are dropped on both
platforms, so a second capture cannot be queued behind the one in progress.

## What is deliberately absent

No installer, no service, no launch agent, no scheduled task, no auto-start, no
registry key, no preference domain, no log file, no temp file, no crash
reporter, no update check, no analytics, no account, no networking crate.

Single-instance detection leaves nothing behind either: on Windows a named
kernel mutex, which the OS releases when the process ends; on macOS a question
to `NSRunningApplication` about the bundle identifier, which stores nothing at
all. Even a crash leaves nothing to clean up.

The config file is read-only from LiteCap's point of view: it is never created,
never rewritten, and its absence is the normal case.

## macOS: permission and identity

Screen Recording is a TCC permission, and TCC grants it to an *application
identity*, not to a file. A bare `cargo build` binary has no identity, so it
can never be granted the permission no matter how many times the user clicks
allow — which is why `scripts/make-app-bundle.sh` exists and why
`--diagnose` reports the bundle identifier alongside the permission state.

LiteCap checks before capturing, and a denied check produces an error that carries
its own remedy rather than a black image. It nudges macOS to show its prompt
once at launch and adds no dialog of its own on top of it.

## The port that does not exist yet

Adding a platform means implementing `Backend` and nothing else.

**Linux.** X11 can do everything the Windows version does. Wayland cannot: by
design, a client may not read the screen or register a global hotkey. The
honest port uses `xdg-desktop-portal`'s Screenshot interface — which shows the
compositor's own picker and returns an image — and leaves the global shortcut
to the desktop environment's own key bindings. LiteCap should say so plainly
rather than promise behaviour a compositor will not allow.

## The transfer interface

`crates/litecap-platform/src/transfer.rs` defines types and a `Transport` trait for
a future "send this to my phone on the same network" feature, plus the only
implementation that exists today: one that refuses to do anything.

It is written down now so that the invariants are attached to the code —
off by default, no implicit network access, no account, no relay server, no
history, no home-grown cryptography — and so the feature, if it is ever built,
is an implementation of a stated contract rather than a redesign of the capture
path. Nothing in the current binary calls it, and no networking dependency
exists to make it possible.

## Why the overlay windows are never destroyed

LiteCap creates one borderless window per screen for the overlay, and keeps them
for the life of the process, hidden between captures. The first version built
them per capture and closed them afterwards, which is the obvious design and
leaks a full-screen window every time: a closed overlay window still carries
around thirty-five retains from inside AppKit — it sits at
`NSScreenSaverWindowLevel`, joins every Space and is marked stationary, and the
window server holds references accordingly — so it never deallocates and its
CoreAnimation backing store stays resident. Measured at one stranded layer per
capture, 2.1 GB after twenty-four of them.

Three attempts to fix that with autorelease pools failed, and two of them
crashed. The rule they established, which is written next to each pool that
remains: **an autorelease pool must not span the overlay's nested event loop.**
AppKit pushes and pops pools of its own inside `nextEventMatchingMask`, and a
pool that is entered before that loop and left after it drains across those,
releasing objects twice — a segfault in `objc_autoreleasePoolPop`. Pools around
a single event dispatch are fine; pools around anything that re-enters the
event machinery are not.

Reuse sidesteps the problem rather than solving it: a window that is not
allocated again cannot leak, however many retains AppKit is holding. It is also
faster, since building a full-screen window is most of the cost of opening the
overlay. The cache is keyed on the screen layout, so rearranging displays
rebuilds it — and strands the old set, which is a real but bounded cost paid
when someone moves a monitor rather than every time they take a screenshot.
