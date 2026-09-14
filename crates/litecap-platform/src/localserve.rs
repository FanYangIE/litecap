//! The one-image web server behind "Send to a device".
//!
//! Deliberately hand-written on `std::net`: two GET routes, `Connection:
//! close`, no keep-alive, no chunking, no compression. Pulling in an async
//! runtime and a hundred crates to serve one PNG for two minutes would cost
//! more than the feature is worth, and this way there is nothing in the
//! dependency tree that can open a socket when LiteCap is not sending something.
//!
//! Everything the outside world can influence is bounded: the request line,
//! the header block, the time a connection may take, and the number of
//! requests that miss before the offer gives up. A request is never parsed
//! beyond its first line.
//!
//! The socket exists only while an [`Offer`] is alive. Dropping it closes the
//! listener and drops the image bytes.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use litecap_core::transfer::{
    self, OfferState, Payload, Route, Token, MAX_STRAY_REQUESTS, OFFER_TTL,
};

use crate::{PlatformError, Result};

/// Longest request line and header block LiteCap will read, in bytes.
const MAX_REQUEST_LINE: u64 = 8 * 1024;
const MAX_HEADERS: u64 = 32 * 1024;
/// How long LiteCap waits for a client to finish asking. A request arrives in
/// one packet on a local network; anything slower is a client that has
/// stopped talking, and connections are served one at a time, so a generous
/// limit here would let one silent client hold up the next.
const READ_TIMEOUT: Duration = Duration::from_secs(1);
/// How long the response may take to go out — a phone on poor Wi-Fi pulling
/// a few megabytes is normal.
const WRITE_TIMEOUT: Duration = Duration::from_secs(15);
/// How often the accept loop looks at the clock and the stop flag.
const TICK: Duration = Duration::from_millis(50);

/// A live offer: a listening socket, and the state the panel reads.
pub struct LiveOffer {
    pub offer: transfer::Offer,
    started: Instant,
    stop: Arc<AtomicBool>,
    delivered: Arc<AtomicU32>,
    thread: Option<JoinHandle<()>>,
}

impl LiveOffer {
    /// Bind a port, start serving `payload`, and return the offer to show.
    ///
    /// `token_bytes` is 16 bytes of operating-system randomness, passed in
    /// because generating it is I/O and `litecap-core` does none.
    pub fn start(payload: Payload, token_bytes: [u8; 16]) -> Result<LiveOffer> {
        let address = lan_address()?;
        let token = Token::from_bytes(token_bytes);

        // Bound to every interface but advertised on one: a phone may arrive
        // over a different interface than the one whose address is in the QR
        // code, and refusing it would be a puzzle rather than a protection.
        let listener = TcpListener::bind(("0.0.0.0", 0))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();

        let stop = Arc::new(AtomicBool::new(false));
        let delivered = Arc::new(AtomicU32::new(0));
        let thread = {
            let (token, stop, delivered) = (token.clone(), stop.clone(), delivered.clone());
            std::thread::Builder::new()
                .name("litecap-deliver".into())
                .spawn(move || serve(listener, payload, token, stop, delivered))?
        };

        Ok(LiveOffer {
            offer: transfer::Offer {
                address: format!("{address}:{port}"),
                token,
            },
            started: Instant::now(),
            stop,
            delivered,
            thread: Some(thread),
        })
    }

    /// What the panel should be showing right now.
    pub fn state(&self) -> OfferState {
        if self.stop.load(Ordering::Relaxed) || self.remaining().is_zero() {
            return OfferState::Expired;
        }
        match self.delivered.load(Ordering::Relaxed) {
            0 => OfferState::Waiting,
            n => OfferState::Delivered(n),
        }
    }

    /// How long the offer has left.
    pub fn remaining(&self) -> Duration {
        OFFER_TTL.saturating_sub(self.started.elapsed())
    }
}

impl Drop for LiveOffer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            // The loop wakes at least every TICK, so this is a short wait and
            // the socket is definitely closed before `drop` returns.
            let _ = thread.join();
        }
    }
}

/// Accept connections until told to stop, the window closes, or too many
/// requests miss.
fn serve(
    listener: TcpListener,
    payload: Payload,
    token: Token,
    stop: Arc<AtomicBool>,
    delivered: Arc<AtomicU32>,
) {
    let started = Instant::now();
    let page = transfer::page_html(&token, &payload.file_name, &size_of(&payload));
    let mut strays = 0;

    while !stop.load(Ordering::Relaxed) && started.elapsed() < OFFER_TTL {
        match listener.accept() {
            Ok((stream, _)) => {
                match handle(stream, &token, &payload, &page) {
                    Some(Route::Image) => {
                        delivered.fetch_add(1, Ordering::Relaxed);
                    }
                    Some(Route::Page | Route::Other) => {}
                    // Somebody guessing at the token, or a connection that
                    // said nothing usable at all.
                    _ => {
                        strays += 1;
                        if strays >= MAX_STRAY_REQUESTS {
                            break;
                        }
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(TICK),
            // A failing accept is not worth spinning on.
            Err(_) => break,
        }
    }
    stop.store(true, Ordering::Relaxed);
}

/// Serve one connection. Returns what was asked for, if anything.
fn handle(stream: TcpStream, token: &Token, payload: &Payload, page: &str) -> Option<Route> {
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(READ_TIMEOUT)).ok()?;
    stream.set_write_timeout(Some(WRITE_TIMEOUT)).ok()?;

    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut line = String::new();
    (&mut reader)
        .take(MAX_REQUEST_LINE)
        .read_line(&mut line)
        .ok()?;

    // "GET /path HTTP/1.1" and nothing else. HEAD is answered like GET
    // without a body, because browsers and link previews send it.
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let target = parts.next().unwrap_or_default().to_string();

    // The headers are read and discarded: nothing here depends on them, but
    // the client will not see the response until its request has been taken.
    drain_headers(&mut reader);

    let route = transfer::route(token, &target);
    let head_only = method == "HEAD";
    let result = match (method.as_str(), route) {
        ("GET" | "HEAD", Route::Page) => respond(
            &stream,
            "200 OK",
            "text/html; charset=utf-8",
            page.as_bytes(),
            None,
            head_only,
        ),
        ("GET" | "HEAD", Route::Image) => respond(
            &stream,
            "200 OK",
            "image/png",
            &payload.png,
            Some(&payload.file_name),
            head_only,
        ),
        // One body for every kind of miss: a wrong token must look exactly
        // like a wrong path.
        _ => respond(
            &stream,
            "404 Not Found",
            "text/plain; charset=utf-8",
            b"Not found\n",
            None,
            head_only,
        ),
    };
    let _ = stream.shutdown(Shutdown::Both);
    result.ok()?;
    match route {
        Route::WrongToken => None,
        // A HEAD is not a delivery; it is a browser looking before it leaps.
        _ if head_only => Some(Route::Page),
        route => Some(route),
    }
}

fn drain_headers(reader: &mut BufReader<TcpStream>) {
    let mut taken = (&mut *reader).take(MAX_HEADERS);
    let mut line = String::new();
    loop {
        line.clear();
        match taken.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) if line == "\r\n" || line == "\n" => break,
            Ok(_) => {}
            Err(_) => break,
        }
    }
}

fn respond(
    mut stream: &TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
    file_name: Option<&str>,
    head_only: bool,
) -> std::io::Result<()> {
    let disposition = match file_name {
        // `inline` so a phone shows the picture; the name is what a save
        // dialog will suggest. Quotes in a name would break the header, and
        // LiteCap's own names never contain any, but strip them regardless.
        Some(name) => format!(
            "Content-Disposition: inline; filename=\"{}\"\r\n",
            name.replace(['"', '\r', '\n'], "")
        ),
        None => String::new(),
    };
    let head = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {len}\r\n\
         {disposition}\
         Cache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Referrer-Policy: no-referrer\r\n\
         Connection: close\r\n\
         \r\n",
        len = body.len(),
    );
    stream.write_all(head.as_bytes())?;
    if !head_only {
        stream.write_all(body)?;
    }
    stream.flush()
}

fn size_of(payload: &Payload) -> String {
    format!("{} KB", payload.png.len().div_ceil(1024))
}

/// The address of this machine on the local network.
///
/// Found by asking the operating system which address it would use to reach
/// the outside world: a UDP socket is *connected* to a documentation address
/// and never written to, so no packet leaves the machine and no name is
/// resolved. It is the only way to get the right answer on a machine with
/// several interfaces without reimplementing the routing table.
pub fn lan_address() -> Result<IpAddr> {
    let socket = UdpSocket::bind(("0.0.0.0", 0))?;
    // TEST-NET-1 (RFC 5737): reserved for documentation, routed nowhere.
    socket.connect(("192.0.2.1", 9))?;
    let addr: SocketAddr = socket.local_addr()?;
    let ip = addr.ip();
    if ip.is_loopback() || ip.is_unspecified() {
        return Err(PlatformError::Network("not on a local network".to_string()));
    }
    Ok(ip)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn payload() -> Payload {
        Payload {
            png: b"\x89PNG\r\n\x1a\nfake-image-bytes".to_vec(),
            file_name: "LiteCap 2026-09-10 12-34-56.png".to_string(),
        }
    }

    /// Talk to the server the way a phone would, over a real socket.
    fn request(offer: &LiveOffer, raw: &str) -> String {
        let mut stream = TcpStream::connect(&offer.offer.address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        stream.write_all(raw.as_bytes()).unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).unwrap();
        String::from_utf8_lossy(&response).into_owned()
    }

    fn live() -> Option<LiveOffer> {
        // Every machine that runs this has a network; a build box in a
        // sandbox may not, and that is not a test failure.
        LiveOffer::start(payload(), [7; 16]).ok()
    }

    #[test]
    fn the_image_is_served_once_the_token_is_right() {
        let Some(offer) = live() else { return };
        let token = offer.offer.token.clone();
        assert_eq!(offer.state(), OfferState::Waiting);

        let page = request(&offer, &format!("GET /s/{token} HTTP/1.1\r\n\r\n"));
        assert!(page.starts_with("HTTP/1.1 200 OK"), "{page}");
        assert!(page.contains("<img src=\"/s/"), "{page}");
        assert_eq!(
            offer.state(),
            OfferState::Waiting,
            "a page is not a delivery"
        );

        let image = request(&offer, &format!("GET /s/{token}/i HTTP/1.1\r\n\r\n"));
        assert!(image.contains("Content-Type: image/png"), "{image}");
        assert!(image.contains("LiteCap 2026-09-10 12-34-56.png"), "{image}");
        assert!(image.contains("fake-image-bytes"), "{image}");
        assert_eq!(offer.state(), OfferState::Delivered(1));

        // Fetching twice is normal — a reload, a second device — and counts.
        request(&offer, &format!("GET /s/{token}/i HTTP/1.1\r\n\r\n"));
        assert_eq!(offer.state(), OfferState::Delivered(2));
    }

    #[test]
    fn a_wrong_token_gets_the_same_404_as_any_other_path() {
        let Some(offer) = live() else { return };
        let wrong = request(&offer, "GET /s/not-the-token HTTP/1.1\r\n\r\n");
        let other = request(&offer, "GET /../../etc/passwd HTTP/1.1\r\n\r\n");
        assert!(wrong.starts_with("HTTP/1.1 404 Not Found"), "{wrong}");
        assert_eq!(
            wrong.split("\r\n\r\n").next(),
            other.split("\r\n\r\n").next(),
            "a miss must not be distinguishable from any other miss"
        );
        assert!(!wrong.contains("fake-image-bytes"));
    }

    #[test]
    fn nonsense_does_not_bring_the_server_down() {
        let Some(offer) = live() else { return };
        let token = offer.offer.token.clone();
        for raw in [
            "\r\n",
            "GET\r\n\r\n",
            "PUT /s/x HTTP/1.1\r\n\r\n",
            "GET / HTTP/1.1\r\nX-Long: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\r\n\r\n",
        ] {
            let _ = request(&offer, raw);
        }
        // Still serving what it is supposed to serve.
        let image = request(&offer, &format!("GET /s/{token}/i HTTP/1.1\r\n\r\n"));
        assert!(image.contains("fake-image-bytes"), "{image}");
    }

    #[test]
    fn a_head_request_gets_the_headers_and_no_body() {
        let Some(offer) = live() else { return };
        let token = offer.offer.token.clone();
        let response = request(&offer, &format!("HEAD /s/{token}/i HTTP/1.1\r\n\r\n"));
        assert!(response.contains("Content-Type: image/png"), "{response}");
        assert!(!response.contains("fake-image-bytes"), "{response}");
        assert_eq!(
            offer.state(),
            OfferState::Waiting,
            "a HEAD is not a delivery"
        );
    }

    /// The socket must be gone the moment the panel is.
    #[test]
    fn dropping_the_offer_closes_the_port() {
        let Some(offer) = live() else { return };
        let address = offer.offer.address.clone();
        drop(offer);
        // The listener is closed inside `drop`, so nothing can connect after.
        let result = TcpStream::connect(&address);
        assert!(result.is_err(), "the port is still open");
    }

    #[test]
    fn scanning_for_the_token_gives_up_quickly() {
        let Some(offer) = live() else { return };
        for _ in 0..MAX_STRAY_REQUESTS {
            let _ = request(&offer, "GET /s/guess HTTP/1.1\r\n\r\n");
        }
        assert_eq!(offer.state(), OfferState::Expired, "still answering");
    }

    /// A browser asks for a favicon every time the page is opened. Counting
    /// those as guesses would end an offer the user is still using.
    #[test]
    fn browser_noise_does_not_use_up_the_offer() {
        let Some(offer) = live() else { return };
        let token = offer.offer.token.clone();
        for _ in 0..(MAX_STRAY_REQUESTS * 2) {
            let _ = request(&offer, "GET /favicon.ico HTTP/1.1\r\n\r\n");
        }
        let image = request(&offer, &format!("GET /s/{token}/i HTTP/1.1\r\n\r\n"));
        assert!(image.contains("fake-image-bytes"), "the offer was ended");
    }

    /// The whole point of the fix: fetch the page, take the image path out of
    /// the HTML the way a browser would, and fetch *that*.
    #[test]
    fn the_link_in_the_page_actually_serves_the_image() {
        let Some(offer) = live() else { return };
        let token = offer.offer.token.clone();
        let page = request(&offer, &format!("GET /s/{token} HTTP/1.1\r\n\r\n"));
        let src = page
            .split("<img src=\"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .expect("the page has an image");
        assert!(
            src.starts_with('/'),
            "a relative src resolves to the wrong path: {src}"
        );

        let image = request(&offer, &format!("GET {src} HTTP/1.1\r\n\r\n"));
        assert!(image.starts_with("HTTP/1.1 200 OK"), "{image}");
        assert!(image.contains("fake-image-bytes"), "{image}");
        assert_eq!(offer.state(), OfferState::Delivered(1));
    }
}
