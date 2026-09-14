//! Local cross-device delivery: the part with no sockets in it.
//!
//! The shape of the feature is inverted from the obvious one, and the reason
//! is worth stating where the code is: **the machine that took the screenshot
//! serves it, and the other device pulls it with a browser.** No discovery, no
//! pairing, no key storage, no app on the phone, and nothing listening except
//! while the user is looking at a panel that says so. `docs/TRANSFER-DESIGN.md`
//! has the full reasoning.
//!
//! Invariants any implementation must keep:
//!
//! 1. **Off by default.** [`crate::Config::transfer_enabled`] is false, and the
//!    capture path must run without ever binding a socket.
//! 2. **No implicit network access.** The socket is opened by an explicit
//!    press, lives as long as one visible panel, and is closed when it goes.
//! 3. **No account, no cloud, no relay, no port mapping.** If the two devices
//!    are not on the same network, the honest answer is that they are not.
//! 4. **No history.** One offer at a time, nothing written down: not what was
//!    sent, not to whom, not when.
//! 5. **No home-grown cryptography.** There is none here to home-grow: the
//!    transfer is plaintext on the user's own network, guarded by an
//!    unguessable one-shot URL and a two-minute window, and the README says so
//!    in those words. The alternatives were a self-signed certificate warning
//!    the user is trained to click through, or an AES implementation in
//!    JavaScript, because `crypto.subtle` does not exist outside a secure
//!    context. Both are worse than saying plainly what this does.

use std::fmt;
use std::time::Duration;

/// How long an offer stays open. Long enough to unlock a phone and find the
/// camera, short enough that a forgotten panel is not a standing invitation.
pub const OFFER_TTL: Duration = Duration::from_secs(120);

/// The number of unknown requests that ends an offer.
///
/// A port scanner on the network should get a handful of 404s and then
/// silence, rather than an oracle it can grind against for two minutes.
pub const MAX_STRAY_REQUESTS: u32 = 20;

/// What is being delivered. One capture, not a filesystem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Payload {
    /// The PNG, already encoded — the same bytes that went to the clipboard.
    pub png: Vec<u8>,
    /// What the file should be called when it is saved on the other device.
    pub file_name: String,
}

/// The secret in the URL. It is the whole of the authentication.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token(String);

impl Token {
    /// Build a token from 16 bytes of operating-system randomness.
    ///
    /// The bytes come from outside because this crate does no I/O, and
    /// entropy is I/O however you dress it up.
    pub fn from_bytes(bytes: [u8; 16]) -> Self {
        Token(base64url(&bytes))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Compare without leaking *where* a wrong token first differs.
    ///
    /// The timing signal across a network request is far below the noise, and
    /// the token is 128 bits of randomness rather than a guessable secret, so
    /// this is belt and braces — but it costs one line.
    pub fn matches(&self, candidate: &str) -> bool {
        let a = self.0.as_bytes();
        let b = candidate.as_bytes();
        if a.len() != b.len() {
            return false;
        }
        a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
    }
}

impl fmt::Display for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// One live offer: an address, a token, and nothing else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    /// `host:port` as the other device must type it.
    pub address: String,
    pub token: Token,
}

impl Offer {
    /// The URL that goes in the QR code and on the clipboard.
    pub fn url(&self) -> String {
        format!("http://{}/s/{}", self.address, self.token)
    }
}

/// What the panel should be showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfferState {
    /// Serving, nobody has fetched it yet.
    Waiting,
    /// Fetched this many times. More than once is normal: a reload, a second
    /// device, a phone that retried over flaky Wi-Fi.
    Delivered(u32),
    /// The window closed. Nothing is being served any more.
    Expired,
}

/// What a request may ask for. Everything but the first two is a 404, and
/// they all get the *same* 404: the difference below is only for counting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// The one page: `/s/<token>`.
    Page,
    /// The image itself: `/s/<token>/i`.
    Image,
    /// A path shaped like an offer with the wrong token — somebody guessing.
    /// These are counted, and enough of them end the offer.
    WrongToken,
    /// Anything else: `/favicon.ico`, `/`, a probe. **Not** counted, because
    /// every browser asks for a favicon on every page load and a user who
    /// reloads twice must not burn through the guess budget.
    Other,
}

/// Route a request target against the live token.
///
/// `target` is the raw path from the request line, query string and all.
pub fn route(token: &Token, target: &str) -> Route {
    // The query string is ignored, but must not smuggle a path past the check.
    let path = target.split(['?', '#']).next().unwrap_or("");
    let Some(rest) = path.strip_prefix("/s/") else {
        return Route::Other;
    };
    let (candidate, tail) = match rest.split_once('/') {
        Some((candidate, tail)) => (candidate, tail),
        None => (rest, ""),
    };
    if !token.matches(candidate) {
        return Route::WrongToken;
    }
    match tail {
        "" => Route::Page,
        "i" => Route::Image,
        _ => Route::WrongToken,
    }
}

/// Where the page's `<img>` points, as an absolute path.
///
/// Absolute on purpose. A relative `i` next to `/s/<token>` resolves against
/// the *directory* — `/s/` — and asks for `/s/i`, which is a wrong token and a
/// 404, and the user gets a page with a blank frame where their screenshot
/// should be. That is exactly what shipped, and it is why the test below
/// resolves the attribute the way a browser would rather than trusting it.
pub fn image_path(token: &Token) -> String {
    format!("/s/{token}/i")
}

/// The page the other device sees: one image, one line of guidance, nothing
/// else — no script, no font, no analytics, nothing loaded from anywhere.
///
/// It is generated here rather than in the platform layer so that "this page
/// reaches out to nothing" is a property a test can assert.
pub fn page_html(token: &Token, file_name: &str, size_label: &str) -> String {
    let strings = crate::i18n::current();
    format!(
        "<!doctype html>\n\
         <html lang=\"{lang}\">\n\
         <head>\n\
         <meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <meta http-equiv=\"Content-Security-Policy\" \
         content=\"default-src 'none'; img-src 'self'; style-src 'unsafe-inline'\">\n\
         <title>{name}</title>\n\
         <style>\n\
         :root {{ color-scheme: dark; }}\n\
         body {{ margin: 0; background: #111; color: #eee;\n\
         font: 15px -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, sans-serif;\n\
         display: flex; flex-direction: column; min-height: 100vh; }}\n\
         img {{ width: 100%; height: auto; display: block; }}\n\
         p {{ margin: 14px 16px 6px; }}\n\
         small {{ margin: 0 16px 20px; color: #999; }}\n\
         </style>\n\
         </head>\n\
         <body>\n\
         <img src=\"{image}\" alt=\"{name}\">\n\
         <p>{hint}</p>\n\
         <small>{name} · {size}</small>\n\
         </body>\n\
         </html>\n",
        image = image_path(token),
        lang = crate::i18n::language().tag(),
        name = escape(file_name),
        size = escape(size_label),
        hint = escape(strings.send_page_hint),
    )
}

/// The five characters that must not end up as markup.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// base64url without padding, which is what a URL wants.
fn base64url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        let digits = [n >> 18, (n >> 12) & 63, (n >> 6) & 63, n & 63];
        // Three input bytes make four characters; two make three, one makes
        // two. No padding: `=` only has to be escaped again later.
        for digit in digits.iter().take(chunk.len() + 1) {
            out.push(ALPHABET[*digit as usize] as char);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token() -> Token {
        Token::from_bytes([
            0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xAA, 0xBB, 0xCC, 0xDD,
            0xEE, 0xFF,
        ])
    }

    #[test]
    fn a_token_is_twenty_two_url_safe_characters() {
        let t = token();
        assert_eq!(t.as_str().len(), 22);
        assert!(
            t.as_str()
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
            "{t}"
        );
        // No padding to escape, and stable across runs for the same bytes.
        assert_eq!(
            t,
            Token::from_bytes([
                0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xAA, 0xBB, 0xCC, 0xDD,
                0xEE, 0xFF,
            ])
        );
    }

    #[test]
    fn base64url_matches_the_standard_vectors() {
        assert_eq!(base64url(b"f"), "Zg");
        assert_eq!(base64url(b"fo"), "Zm8");
        assert_eq!(base64url(b"foo"), "Zm9v");
        assert_eq!(base64url(b"foob"), "Zm9vYg");
        assert_eq!(base64url(b"fooba"), "Zm9vYmE");
        assert_eq!(base64url(b"foobar"), "Zm9vYmFy");
        // The two characters that differ from plain base64.
        assert_eq!(base64url(&[0xFF, 0xEF, 0xBF]), "_--_");
    }

    #[test]
    fn the_url_is_what_goes_in_the_qr_code() {
        let offer = Offer {
            address: "192.168.1.23:54321".into(),
            token: token(),
        };
        assert_eq!(
            offer.url(),
            format!("http://192.168.1.23:54321/s/{}", token())
        );
    }

    #[test]
    fn only_the_two_real_paths_are_served() {
        let t = token();
        assert_eq!(route(&t, &format!("/s/{t}")), Route::Page);
        assert_eq!(route(&t, &format!("/s/{t}/i")), Route::Image);
        assert_eq!(route(&t, &format!("/s/{t}?v=1")), Route::Page);
        assert_eq!(route(&t, &format!("/s/{t}/i?v=1")), Route::Image);
    }

    /// Everything that is not exactly right is indistinguishable from
    /// everything else that is not exactly right.
    /// The bug that shipped: a browser resolves a relative `src` against the
    /// directory of the page's path, so `i` next to `/s/<token>` asks for
    /// `/s/i` — a wrong token, a 404, and a blank picture on the phone. The
    /// only honest test is to resolve it the way a browser would and route
    /// the result.
    #[test]
    fn the_image_the_page_points_at_is_the_image_the_server_serves() {
        let t = token();
        let html = page_html(&t, "x.png", "1 × 1");
        let src = html
            .split("<img src=\"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .expect("the page has an image");
        assert_eq!(route(&t, &resolve(&format!("/s/{t}"), src)), Route::Image);
        // And it survives the trailing slash a browser may or may not add.
        assert_eq!(route(&t, &resolve(&format!("/s/{t}/"), src)), Route::Image);
    }

    /// Resolve `src` against the page at `base`, the way a browser does.
    fn resolve(base: &str, src: &str) -> String {
        if src.starts_with('/') {
            return src.to_string();
        }
        let directory = &base[..=base.rfind('/').unwrap()];
        format!("{directory}{src}")
    }

    /// A browser asks for a favicon on every page load. If that counted as a
    /// guess, two reloads would eat a fifth of the budget.
    #[test]
    fn ordinary_browser_noise_is_not_counted_as_guessing() {
        let t = token();
        for target in ["/favicon.ico", "/", "/apple-touch-icon.png", "/robots.txt"] {
            assert_eq!(route(&t, target), Route::Other, "{target}");
        }
        for target in [&format!("/s/{t}x"), "/s/wrong", &format!("/s/{t}/nope")] {
            assert_eq!(route(&t, target), Route::WrongToken, "{target}");
        }
    }

    #[test]
    fn a_wrong_token_looks_like_any_other_wrong_path() {
        let t = token();
        for target in [
            "/",
            "/s/",
            "/s/wrong",
            "/index.html",
            "/../etc/passwd",
            "/s//i",
            &format!("/s/{t}x"),
            &format!("/s/{}", &t.as_str()[..21]),
            &format!("/s/{t}/i/i"),
            &format!("/s/{t}/../x"),
            &format!("/S/{t}"),
            // A query string must not smuggle a path in.
            &format!("/nope?/s/{t}"),
        ] {
            assert!(
                matches!(route(&t, target), Route::WrongToken | Route::Other),
                "{target} was served"
            );
        }
    }

    #[test]
    fn token_comparison_rejects_lengths_and_contents() {
        let t = token();
        assert!(t.matches(t.as_str()));
        assert!(!t.matches(""));
        assert!(!t.matches(&t.as_str()[..21]));
        assert!(!t.matches(&format!("{t}x")));
        let mut wrong = t.as_str().to_string();
        wrong.replace_range(0..1, "z");
        assert!(!t.matches(&wrong));
    }

    /// The page must not be able to phone home, whatever is in the file name.
    #[test]
    fn the_page_loads_nothing_from_anywhere() {
        let html = page_html(&token(), "LiteCap 2026-09-10 12-34-56.png", "1512 × 861");
        assert!(!html.contains("http://"), "{html}");
        assert!(!html.contains("https://"), "{html}");
        assert!(!html.contains("<script"), "{html}");
        // The only resource it fetches is the image, relatively.
        assert!(html.contains(&format!("<img src=\"{}\"", image_path(&token()))));
        assert_eq!(html.matches("src=").count(), 1);
        assert!(html.contains("default-src 'none'"));
    }

    #[test]
    fn a_hostile_file_name_cannot_become_markup() {
        let html = page_html(&token(), "<script>alert('x')</script>.png", "1 × 1");
        assert!(!html.contains("<script>"));
        assert!(html.contains("&lt;script&gt;"));
    }

    #[test]
    fn the_window_is_two_minutes() {
        assert_eq!(OFFER_TTL, Duration::from_secs(120));
    }
}
