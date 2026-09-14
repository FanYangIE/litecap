# Bringing Windows up to the macOS feature set

LiteCap's Windows build is the original MVP: hotkey, frozen-desktop overlay,
drag-to-select, clipboard, "Save as", tray. Everything that came after —
the annotation editor, window snapping, settings, languages, delivery — was
built on macOS first. This is the list of what is missing, in the order it is
worth doing, and how the work is verified from a machine that is not running
Windows.

## Driving the Windows VM from the host

The Windows guest runs under UTM with the QEMU guest agent, and that is enough
for a full automated GUI test from macOS — no manual steps, no screen sharing:

```sh
UTMCTL=/Applications/UTM.app/Contents/MacOS/utmctl
$UTMCTL file push <vm> 'C:\Users\Public\lct\litecap.exe' < litecap.exe
$UTMCTL exec <vm> --cmd "cmd.exe" "/c" '...'      # runs as SYSTEM, session 0
$UTMCTL file pull <vm> 'C:\Users\Public\lct\shot.png' > shot.png
```

**`exec` lands in session 0**, where there is no desktop: a GUI program started
there is invisible and `CopyFromScreen` fails with "The handle is invalid".
The way into the user's own session is a scheduled task with `/it`, which
borrows the interactive token and needs no password:

```sh
schtasks /create /tn T /tr C:\path\run.bat /sc once /st 00:00 /ru <machine>\<user> /it /f
schtasks /run /tn T
```

Point `/tr` at a `.bat`; passing a command line with arguments gets its quotes
eaten by cmd. From inside that task, PowerShell can drive the whole product:
`keybd_event` for the global hotkey (`SendKeys` does **not** trigger one),
`SetCursorPos` + `mouse_event` for drags, and `CopyFromScreen` for screenshots
that come back over `file pull`.

Two things make a test read wrong rather than fail:

* **Toolbar coordinates move with the crop.** Use the same selection every run
  and measure the buttons once from a screenshot.
* **Kill *every* litecap process, not `Get-Process litecap`.** A copy
  downloaded to the desktop is called `LiteCap-0.9.0-x64.exe`, holds the
  single-instance mutex, and makes every freshly pushed build exit on startup
  while the test reports nothing wrong. Match `*litecap*`.
* **PowerShell turns `$null` into `""` for a `string` P/Invoke argument.**
  `FindWindow("SnapHostWindow", $null)` therefore looks for a window whose
  title is empty and finds nothing. Enumerate and compare class names instead.
* **`WM_KILLFOCUS` is not proof the session died.** The overlay cancels itself
  when it loses focus, so a test that only checks `Get-Process litecap` will
  report success while the overlay is long gone — the tray app is still
  running. Check a screenshot.
* **Test the mosaic on a checkerboard.** On a plain background — a black
  terminal, a smooth gradient — pixelation is invisible, and three separate
  runs were misread before that was noticed.

## How the rest is written without a Windows machine

`cargo check --target x86_64-pc-windows-msvc` type-checks the whole Windows
backend here: `rustc` has the target's standard library, and checking does not
link, so no MSVC toolchain is needed. That is not nothing — it catches every
wrong signature, every missing feature flag in `windows-sys`, every mismatched
type against the real Win32 bindings, and it already caught one break that
would have shipped.

The MVP ran on real hardware for the first time on 2026-09-11 and worked:
hotkey, overlay, drag-select, clipboard, save-as and tray. Everything added
after that — the entire editor — is again unrun code, and the note below
applies to it exactly as it did to the MVP.

What checking cannot do is run. Nothing newly written below has ever executed. Every visual
decision, every DPI conversion, every message-loop assumption is unverified
until it runs on real hardware, and the feedback loop is the one thing this
work needs that the code cannot supply.

## The gap

| Area | macOS | Windows | What it needs |
|---|---|---|---|
| Capture, selection, clipboard, save, tray, toast | ✓ | ✓ | — |
| **Annotation editor** | ✓ | ✓ | Done 2026-09-11: overlay phases, routing, GDI+ rendering, `compose` |
| **Toolbar** | ✓ | ✓ | Done |
| **Mosaic** | ✓ | ✓ | Done: widened-path clip, cached per block size |
| **Text tool** | NSTextView | ✓ | Done 2026-09-11: child `EDIT`, subclassed for Return/Escape. **IME untested — see below** |
| **Magnifier** | ✓ | ✓ | Done 2026-09-11: `StretchBlt` at `COLORONCOLOR` + GDI+ overlay |
| **Window snapping** | ✓ | ✓ | Done 2026-09-11: `EnumWindows` in Z order + `DWMWA_EXTENDED_FRAME_BOUNDS` |
| **Settings window** | ✓ | ✓ | Done 2026-09-12: Win32 controls, measured layout, subclassed hotkey recorder |
| **Languages in the tray** | ✓ | ✓ | Done 2026-09-12: tray menu and overlay hint use the catalogue |
| **Send to a device** | ✓ | ✓ | Done 2026-09-12: panel, QR blit, countdown, copy link |
| **Share sheet** | AirDrop | — | `IDataTransferManagerInterop`, which is where Nearby Share lives |
| **Self-update** | ✓ | ✓ | Done 2026-09-12: WinHTTP + the rename dance, verified end to end |
| **Packaging** | `.app` + signed `.dmg` | `.exe` with icon | Icon done 2026-09-12; signing and SmartScreen still open |

## Order

1. ~~**The editor.**~~ Done 2026-09-11 — rectangle, ellipse, arrow, pen and
   mosaic, with the toolbar, crop frame, grips, undo/redo and `compose`. The
   text tool is deliberately left out: it needs a child `EDIT` control and the
   IME that comes with it, and that is the one part most likely to be wrong
   without an IME to test against. `EditAction::RequestText` is routed to a
   no-op rather than half-placing a label.
2. ~~**The text tool.**~~ Done 2026-09-11. A real `EDIT` control, subclassed so
   Return and Escape reach the overlay — but only when `ImmGetCompositionString`
   says the IME is not composing, because Return confirms a candidate and
   stealing it would commit half a word.

   **The IME path has never actually run.** The test machine has only
   `en-IE, en-GB` installed, so every automated run typed ASCII. Everything
   around it is verified — the field opens, takes focus without cancelling the
   capture, accepts text, commits on Return, reopens on a double click with the
   old wording selected — but the one case the control exists *for* needs a
   machine with a Chinese, Japanese or Korean IME.
3. ~~**Window snapping.**~~ Done 2026-09-11. `EnumWindows` gives Z order, which
   is the order `selection` wants; geometry comes from
   `DWMWA_EXTENDED_FRAME_BOUNDS`, **not** `GetWindowRect` — the latter includes
   the invisible resize border, and a notepad moved to 600x400 measures 590x395
   once the shadow is excluded. Verified by snapping to exactly that window and
   checking the clipboard came back 590x395. Cloaked windows are skipped, or a
   window on another virtual desktop leaves a full-size phantom that swallows
   every hover.
4. ~~**The magnifier.**~~ Done 2026-09-11. `StretchBlt` with
   `SetStretchBltMode(COLORONCOLOR)` — the default mode interpolates, and an
   interpolated magnifier defeats the whole point: the pixel under the pointer
   has to stay a hard-edged square.
5. ~~**Languages and the tray.**~~ Done 2026-09-12. The tray menu and the
   overlay hint read `i18n::current()`, and `GetUserPreferredUILanguages`
   supplies the system's ordered preferences. The strings were always there;
   nothing had been reading them.
6. ~~**Send to a device.**~~ Done 2026-09-12. `localserve` and `qr::render`
   were both already portable, so this is a window: blit the code, show the
   address, count down, copy, stop. Closing the panel drops the `LiveOffer`,
   which is what closes the socket — there is no "stop" that leaves something
   running.

   Two things a Win32 layout gets wrong by default and that testing caught:
   a plain `STATIC` only breaks at spaces, so a URL with a random token was
   clipped mid-token (`SS_EDITCONTROL` fixes it), and the warning's second line
   was painted under the status row until every label was measured for the
   number of lines it actually needs.

   **The first send raises the Windows Firewall prompt** ("allow public and
   private networks"), with Publisher: Unknown while the binary is unsigned.
   That is the same conversation as SmartScreen, and the same answer.
7. ~~**Self-update.**~~ Done 2026-09-12, and verified against a real server:
   0.9.0 fetched a signed manifest, checked the Ed25519 signature, downloaded
   0.9.1, matched its SHA-256, renamed itself to `.old`, wrote the new binary
   into its own name, restarted, and deleted the `.old` on that next start.

   **It does not verify who signed the replacement.** macOS refuses an update
   whose code signature differs from the running app's; there is no equivalent
   here because the Windows build is unsigned and there is nothing to compare
   against. When a certificate exists, checking the Authenticode signature of
   the download against the running image belongs in `windows/update.rs`, and
   shipping signed builds without it would be a mistake.
8. ~~**Packaging: the icon.**~~ Done 2026-09-12. `examples/make_ico.rs` writes a
   six-size `.ico` (PNG payloads, which ICO has accepted since Vista) and
   `build.rs` calls `windres` to put it and a VERSIONINFO block in the PE
   resources. `scripts/make-windows-exe.sh` does both and **fails** if the
   `.rsrc` section is missing — windres failing is only a warning, so without
   that check a build silently ships the blank-page icon again.

   **Signing is still open.** An unsigned download still gets SmartScreen, and
   that is a certificate, not code.

## Foundations already laid

* `windows/gdiplus.rs` — anti-aliased drawing on the same `HDC` the overlay
  already blits into: pens with round caps, brushes, polygons, ellipses, text
  and measurement. GDI cannot draw a decent ellipse or a smooth pen stroke;
  GDI+ ships with Windows, needs no COM, and its flat API wraps cleanly.
* `windows/render.rs` — the counterpart of `macos/render.rs`, drawing the same
  core types in the same order so the two platforms cannot drift into looking
  like different products.

## What is needed from a person with a Windows machine

1. **Somewhere to run it.** Ideally Windows 11 *and* Windows 10, since both are
   in scope. A VM is fine for most of it; a VM is *not* fine for judging DPI
   scaling or multi-monitor behaviour.
2. **A build, or the ability to make one.** Either:
   * `rustup` plus the Visual Studio Build Tools with the "Desktop development
     with C++" workload, then `cargo build --release`; or
   * a Git repository this can be pushed to, and CI that builds the `.exe` as
     an artifact — the workflow is a dozen lines and can be written here.
3. **The details that change the code**: which Windows versions, what display
   scaling (100/125/150%), whether there is a multi-monitor setup with *mixed*
   scaling, and whether an IME is in use — the text tool is the part most
   likely to be wrong without one to test against.
4. **Willingness to run the manual tests.** `docs/MANUAL-TESTS.md` has a
   Windows column; the rows about DPI, mixed scaling and the secure desktop
   cannot be checked any other way.
5. **A decision, later, about signing.** An unsigned `.exe` downloaded from the
   internet gets a SmartScreen warning. That is a cost of distribution, not of
   development, so it can wait — but it will not go away by itself.
