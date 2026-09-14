# Local cross-device delivery — a design, not yet an implementation

Status: **built**, in the order this document proposed, with the three open
questions answered by the owner: plaintext accepted, both halves shipped,
two-minute window. What follows is the design as implemented; the decisions and
their costs are unchanged from the proposal.

Where it lives: `litecap-core/src/transfer.rs` (offer, routing, page),
`litecap-core/src/qr.rs` (grid and rendering), `litecap-platform/src/localserve.rs`
(the socket, portable), `litecap-platform/src/macos/sendpanel.rs` (the panel) and
`litecap-platform/src/macos/airdrop.rs`.

## What the feature has to be

The brief's invariants do most of the design work, so they come first:

* no account, no cloud, no relay server;
* no network at all unless the user asks for it, per capture;
* no background service, no auto-start, nothing listening when the user is not
  actively sending something;
* no litter: nothing persisted that an uninstall would leave behind;
* no home-grown cryptography;
* minimal permissions.

Read together, they rule out most of what "cross-device transfer" usually
means. What is left is narrow, which is good: a narrow feature can be finished
and can be trusted.

## The insight: make the sender the server

The obvious shape — LiteCap discovers devices, pairs with them, pushes a file — is
the expensive one. It needs discovery (mDNS), pairing (key storage), a receiver
running on the other device (an app LiteCap does not have and should not grow), and
a listener that must be up when a transfer arrives (a background service the
brief forbids).

Invert it. **The machine that took the screenshot serves it, once, and the other
device pulls it with a browser.**

That single decision removes, in one go:

| Removed | Because |
|---|---|
| Discovery (mDNS/Bonjour) | The QR code carries the address. Nothing is advertised, nothing is browsed. |
| macOS Local Network permission | It gates *outgoing* local traffic and service browsing. LiteCap only listens. (Verify on 15+ before shipping — see "To verify".) |
| Pairing, key storage, device list | There is nothing to remember between transfers. |
| A receiving app on the phone | Every phone already has a camera and a browser. |
| A background listener | The socket exists only while the "Send" panel is open. |
| Persisted state | One boolean in `litecap.toml`, and that is the whole footprint. |

It also covers more devices than pairing would: anything with a browser can
receive — Android, iPhone, a Windows laptop, a colleague's phone, a smart TV.

## The flow

1. The user finishes a capture and presses **Send** in the editor toolbar
   (the button only exists when the feature is switched on in Settings).
2. The capture is copied to the clipboard exactly as it is today — the delivery
   is *extra*, never a replacement for the normal path.
3. A panel appears: a QR code, the URL in text under it, a countdown, and
   **Stop**. LiteCap is now listening on an ephemeral port on the LAN.
4. The phone points its camera at the QR code and opens the link. A one-page
   site shows the image, full width, with "long-press to save" underneath.
5. The panel says "delivered" when the image has been fetched. When the user
   presses Stop, closes the panel, or the countdown runs out, the socket closes
   and the bytes are dropped.

Nothing is written to disk at any point: the PNG is served from the same buffer
that went to the clipboard. "Screenshots are only written to disk when you use
Save as" stays true.

## What it is made of

| Piece | Choice | Why |
|---|---|---|
| HTTP server | Hand-written, `std::net::TcpListener` + a thread per connection | Two GET routes and `Connection: close`. Pulling in hyper/tokio would add an async runtime and hundreds of crates to a menu-bar app that must stay small. |
| Routes | `GET /s/<token>` → page, `GET /s/<token>/i` → PNG, everything else → 404 | No listing, no other verbs, no keep-alive gymnastics. |
| Token | 128 bits from the OS CSPRNG, base64url, compared in constant time | It *is* the capability; nothing else authenticates the request. |
| QR | A pure-Rust encoder (`qrcode` or `fast_qr`), pinned, rendered with the drawing code the icon and toolbar already use | Reed–Solomon is not worth hand-rolling; the crate is small and auditable. |
| Address | `UdpSocket::connect("192.0.2.1:1")` (TEST-NET, no packets) → `local_addr()` | The address the OS would actually use to leave the machine. Falls back to letting the user pick when there are several. |
| Port | `:0`, chosen by the OS, different every time | Nothing to scan for, nothing to configure. |
| Lifetime | Closes on Stop, on panel close, or after a timeout (2 minutes, configurable) | The socket's lifetime is the panel's lifetime, visibly. |
| Rate limit | Stop serving after ~20 bad paths | A LAN port scanner should get one 404 and then nothing. |

Portable: `TcpListener` and threads are the same on Windows, so the Windows
build gets the feature when it gets a panel to show the QR in.

## Security, stated plainly

**The image travels unencrypted on the local network.** That is a deliberate
choice, and it is the one part of this design I would put in front of you
before writing any code.

The tempting alternative — put a key in the URL fragment and decrypt in the
page with WebCrypto, so a sniffer sees only ciphertext — **does not work**:
`crypto.subtle` is only available in a secure context, and `http://192.168.x.x`
is not one. The remaining ways to encrypt are:

* **HTTPS with a self-signed certificate.** The phone shows a full-page "Not
  Private" warning that the user must tap through. Teaching users to click
  through certificate warnings is worse than the problem it solves.
* **Ship an AES implementation in JavaScript.** Home-grown cryptography, which
  the brief rules out, and rightly.

So: plaintext, with an unguessable single-use URL, on a network the user
already trusts enough to be on. What that means concretely:

* Someone on the same network who can passively capture traffic **can see the
  image** (realistic on open Wi-Fi and on WPA2-personal networks where they
  know the password; not on a switched wired LAN, and much harder on WPA3).
* Someone who cannot see the URL cannot guess it: 128 bits, a two-minute
  window, and the server stops answering after a handful of misses.
* LiteCap never becomes reachable from the internet: it binds to a private
  address, advertises nothing, and must never speak UPnP/NAT-PMP.
* Someone looking at the user's screen can scan the QR code. This is why the
  window is short and the panel is explicit.

The README must say this in the same plain words, next to the sentence that
promises LiteCap does not upload anything. A privacy promise with an unmentioned
exception is worse than no promise.

## The other half, almost free: AirDrop

For Apple device to Apple device, the right answer is not LiteCap's LAN server —
it is AirDrop, which is already installed, already encrypted, already
peer-to-peer, and needs no Wi-Fi network at all.

`NSSharingService` can be asked for the AirDrop service *specifically*, rather
than opening the whole share sheet — which matters, because the full sheet puts
Mail and Messages (and therefore the internet) one click away from a feature
that claims to be local. "Send via AirDrop" is a dozen lines of platform code
and no new dependency.

Recommendation: **ship AirDrop first**, as its own toolbar action on macOS, and
the QR delivery second for everything that is not an Apple device. If only one
of the two ever gets built, AirDrop is the one with the better ratio of value
to risk — and the QR path is the one that makes Android, Windows and other
people's phones work.

## What this design deliberately does not do

* **No receiving.** LiteCap does not accept incoming files. Cross-device delivery
  is one-way, out of the machine that took the screenshot.
* **No pairing, no device list, no history.** Nothing to leak, nothing to
  migrate, nothing to delete.
* **No discovery.** No mDNS, no broadcast, no "devices near you".
* **No relay, ever.** If the two devices are not on the same network, the
  honest answer is "they are not on the same network".
* **No arbitrary file transfer.** This carries a capture, not a filesystem.

## What the placeholder got wrong

`transfer.rs` assumes a **push** model with `PairedDevice`s. The pull model
makes that wrong in a way worth correcting rather than working around: there
are no paired devices, so the trait should be about offers, not peers.

```rust
pub struct Offer { pub url: String, pub expires_at: Instant }
pub enum OfferState { Waiting, Delivered { at: Instant }, Expired }

pub trait Delivery {
    fn offer(&self, payload: Payload, ttl: Duration) -> Result<Offer, TransferError>;
    fn state(&self, offer: &Offer) -> OfferState;
    fn stop(&self, offer: Offer);
}
```

The five invariants in that module's header survive unchanged, except the third
("pairing is local, QR carrying a public key") which becomes simpler: the QR
carries a URL and a one-shot token, and there is no key to store.

## Landing it, in order

1. **AirDrop action** (macOS only): toolbar item, `NSSharingService`, one
   manual test matrix. No new dependency, no new permission, no config.
2. **`[transfer] enabled = false`** in `litecap.toml` plus a Settings checkbox
   whose label says exactly what turning it on allows.
3. **The offer engine in `litecap-core`**: token generation, the state machine
   (Waiting → Delivered → Expired), the URL format, the rate limit. Pure logic,
   fully testable without a socket.
4. **The server in `litecap-platform`**: listener, two routes, timeouts, byte
   caps, shutdown. Portable, no platform code.
5. **The panel**: QR rendering, address selection, countdown, Stop.
6. **The README rewrite**: the privacy section, honestly.

Steps 3 and 4 are the ones with tests worth writing before the code: a request
for the wrong token, a request after expiry, a truncated request line, a
request with a 10 MB header, two devices fetching at once, and shutdown while a
response is in flight.

## Verified while building

* An inbound-only listener raises **no** macOS 15 Local Network prompt: the
  panel serves and a phone loads the page with nothing asked of the user.
* `NSSharingService` AirDrop works from the self-signed bundle, unsandboxed,
  with no entitlement.
* The page, the headers and the 404-for-everything-else behave as designed
  against a real client (`curl` and a browser), including `HEAD`.

## What went wrong once, and the rule it produced

The first build served a page whose image tag was `<img src="i">`. Every test
passed and every `curl` fetched the picture, because a test types the path it
wants. A browser does not: it resolves a relative `src` against the *directory*
of the page's path, so `i` beside `/s/<token>` asks for `/s/i` — a wrong token,
a 404, and a blank frame where the screenshot should be. On a phone, which is
the only place this feature is ever used, it was broken from the first minute.

The image path is now absolute, and two tests stand in that gap: one in
`litecap-core` resolves the `src` out of the generated HTML the way a browser
would and routes it; one in `litecap-platform` fetches the page over a socket,
pulls the `src` out of the response and fetches *that*. The rule for anything
served to another device: **fetch what the page points at, not what you meant
it to point at** — and look at it rendered in a real browser before believing
it works.

The same bug uncovered a second one: a browser asks for `/favicon.ico` on every
page load, and those 404s were counted against the twenty-strike limit meant
for token guessing. Reloading the page a few times could end an offer the user
was still using. Only paths shaped like an offer are counted now.

## Still to verify on hardware this machine does not have

* Does the **Application Firewall** prompt for incoming connections when it is
  switched on, and does a signed LiteCap only prompt once?
* iOS Safari and Android Chrome: does press-and-hold → save work on the served
  page, and what does the saved file end up being called?
* A second machine on the same network, and a phone: the whole flow end to end
  over real Wi-Fi rather than through the loopback interface.
