//! Checking for, and validating, a newer release.
//!
//! LiteCap is a tool that promised not to talk to the network. It now can, in
//! one place and for one purpose: asking whether there is a newer version.
//!
//! That used to happen only when the user picked "Check for Updates" from the
//! menu, which meant a fix reached only the people who thought to look for
//! one. It now also happens on a [`Schedule`] — a few minutes after launch and
//! about once a day after that, switchable off in the settings. A check is
//! still a GET of a small signed text file, it still installs nothing by
//! itself, and it still has no background thread: the event loop wakes up for
//! it the same way it wakes up to retire a confirmation.
//!
//! # What arrives from the network is not trusted
//!
//! An updater that downloads and runs code is the most dangerous thing in an
//! application, so everything here is built to be suspicious:
//!
//! * The feed URL and the public key are **compiled in**, not configurable. A
//!   config file an attacker can edit must not be able to redirect updates.
//! * The manifest is **signed** with Ed25519 and verified before a single
//!   field is believed. Verification uses `ed25519-dalek` rather than anything
//!   hand-rolled.
//! * The downloaded file is checked against the **SHA-256 in the signed
//!   manifest**, so the signature covers the payload transitively.
//! * A build without both a feed and a key cannot check at all: the code path
//!   does not exist for it, and the menu item says so.
//!
//! The platform layer adds one more check that only it can make: the new
//! application must be signed by the same certificate as the running one.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ed25519_dalek::{Signature, VerifyingKey};
use sha2::{Digest, Sha256};

/// Where releases are published. Absent unless the build set it.
pub const FEED_URL: Option<&str> = option_env!("LITECAP_UPDATE_FEED");

/// The Ed25519 public key releases are signed with, as 64 hex characters.
pub const PUBLIC_KEY: Option<&str> = option_env!("LITECAP_UPDATE_PUBLIC_KEY");

/// Whether this build can check for updates at all.
/// When LiteCap should look at the feed next.
///
/// Deliberately not a stored "last checked" timestamp: LiteCap writes nothing
/// to disk until a setting is changed, and a menu bar app that starts with the
/// session already gets a fresh launch roughly once a day. So the schedule
/// lives in memory and resets with the process.
///
/// The first check waits a few minutes rather than firing at launch. Logging
/// in is the busiest moment a machine has, it is exactly when the user is
/// least interested in an update, and a thousand copies starting at nine
/// o'clock should not all arrive in the same second -- hence the jitter, which
/// comes from the clock rather than from a random number generator LiteCap
/// would otherwise have no use for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Schedule {
    due: Instant,
}

/// Long enough to be out of the way of logging in.
const FIRST_DELAY: Duration = Duration::from_secs(3 * 60);
/// Spread, added to both the first check and every one after it.
const SPREAD: Duration = Duration::from_secs(10 * 60);
/// Daily. A screenshot tool is not worth asking more often than that.
const INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

impl Schedule {
    /// The schedule a process starts with.
    pub fn new(now: Instant) -> Schedule {
        Schedule {
            due: now + FIRST_DELAY + jitter(SPREAD),
        }
    }

    /// Whether a check is due. Cheap enough to ask on every turn of an event
    /// loop, which is where it is asked from.
    pub fn due(&self, now: Instant) -> bool {
        now >= self.due
    }

    /// When the event loop should next wake up, if it is otherwise idle.
    pub fn next(&self) -> Instant {
        self.due
    }

    /// Called after a check, whatever came of it. A failed check waits just as
    /// long as a successful one: a machine that is offline should not spend
    /// the day retrying, and there is nothing time-critical about the answer.
    pub fn checked(&mut self, now: Instant) {
        self.due = now + INTERVAL + jitter(SPREAD);
    }
}

/// A spread of up to `span`, taken from the clock's sub-second digits.
fn jitter(span: Duration) -> Duration {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64)
        .unwrap_or(0);
    Duration::from_millis(nanos % span.as_millis().max(1) as u64)
}

pub fn is_configured() -> bool {
    FEED_URL.is_some() && PUBLIC_KEY.is_some()
}

/// A three-part version, compared numerically.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl Version {
    /// Parse `1.2.3`. Missing parts are zero, so `1.2` is `1.2.0`.
    pub fn parse(text: &str) -> Option<Version> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        let mut parts = text.split('.');
        let mut next = || -> Option<u32> {
            match parts.next() {
                Some(part) => part.trim().parse().ok(),
                None => Some(0),
            }
        };
        let major = next()?;
        let minor = next()?;
        let patch = next()?;
        // Anything after the third part is not a version LiteCap understands.
        if parts.next().is_some() {
            return None;
        }
        Some(Version {
            major,
            minor,
            patch,
        })
    }

    pub fn current() -> Version {
        Version::parse(crate::VERSION).unwrap_or(Version {
            major: 0,
            minor: 0,
            patch: 0,
        })
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// What a release feed says about the newest build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub version: Version,
    /// Where the disk image is.
    pub url: String,
    /// Its SHA-256, lower-case hex.
    pub sha256: String,
    /// What changed, shown to the user before installing.
    pub notes: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum UpdateError {
    /// This build has no feed or no key compiled in.
    NotConfigured,
    /// The manifest did not parse, or a required field was missing.
    Malformed(&'static str),
    /// The signature did not verify against the compiled-in key.
    BadSignature,
    /// The download did not match the hash the signed manifest gave.
    BadDigest,
}

impl std::fmt::Display for UpdateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UpdateError::NotConfigured => write!(f, "no update feed is configured"),
            UpdateError::Malformed(what) => write!(f, "the release manifest is malformed: {what}"),
            UpdateError::BadSignature => {
                write!(
                    f,
                    "the release manifest is not signed by this application's key"
                )
            }
            UpdateError::BadDigest => write!(f, "the download does not match the signed checksum"),
        }
    }
}

impl std::error::Error for UpdateError {}

/// The URL the detached signature lives at, given the feed URL.
pub fn signature_url(feed: &str) -> String {
    format!("{feed}.sig")
}

/// Decode lower- or upper-case hex.
pub fn from_hex(text: &str) -> Option<Vec<u8>> {
    let text = text.trim();
    if text.len() % 2 != 0 {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}

/// Encode as lower-case hex.
pub fn to_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    to_hex(&Sha256::digest(bytes))
}

/// Verify a detached Ed25519 signature over `message` with the compiled-in key.
pub fn verify(message: &[u8], signature_hex: &str) -> Result<(), UpdateError> {
    let key_hex = PUBLIC_KEY.ok_or(UpdateError::NotConfigured)?;
    verify_with(message, signature_hex, key_hex)
}

/// The same check against an explicit key, so it can be tested.
pub fn verify_with(
    message: &[u8],
    signature_hex: &str,
    public_key_hex: &str,
) -> Result<(), UpdateError> {
    let key_bytes: [u8; 32] = from_hex(public_key_hex)
        .ok_or(UpdateError::Malformed("public key is not hex"))?
        .try_into()
        .map_err(|_| UpdateError::Malformed("public key is not 32 bytes"))?;
    let signature_bytes: [u8; 64] = from_hex(signature_hex)
        .ok_or(UpdateError::Malformed("signature is not hex"))?
        .try_into()
        .map_err(|_| UpdateError::Malformed("signature is not 64 bytes"))?;

    let key = VerifyingKey::from_bytes(&key_bytes).map_err(|_| UpdateError::BadSignature)?;
    key.verify_strict(message, &Signature::from_bytes(&signature_bytes))
        .map_err(|_| UpdateError::BadSignature)
}

/// Parse a manifest **after** its signature has been checked.
///
/// Takes the raw bytes it was signed as, so a caller cannot accidentally
/// verify one thing and parse another.
pub fn parse_manifest(signed: &str) -> Result<Manifest, UpdateError> {
    let mut version = None;
    let mut url = None;
    let mut sha256 = None;
    let mut notes = String::new();

    for line in signed.lines() {
        let line = match line.find('#') {
            Some(i) => &line[..i],
            None => line,
        };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim().trim_matches('"');
        match key.trim().to_ascii_lowercase().as_str() {
            "version" => version = Version::parse(value),
            "url" => url = Some(value.to_string()),
            "sha256" => sha256 = Some(value.trim().to_ascii_lowercase()),
            "notes" => notes = value.to_string(),
            _ => {}
        }
    }

    let version = version.ok_or(UpdateError::Malformed("no usable version"))?;
    let url = url.ok_or(UpdateError::Malformed("no url"))?;
    let sha256 = sha256.ok_or(UpdateError::Malformed("no sha256"))?;
    if from_hex(&sha256).map(|d| d.len()) != Some(32) {
        return Err(UpdateError::Malformed("sha256 is not a 32-byte hex digest"));
    }
    // A feed that could point anywhere is a feed that could point at anything.
    if !url.starts_with("https://") {
        return Err(UpdateError::Malformed("url is not https"));
    }

    Ok(Manifest {
        version,
        url,
        sha256,
        notes,
    })
}

/// Verify and parse in one step, which is the only way callers should do it.
pub fn read_manifest(signed: &[u8], signature_hex: &str) -> Result<Manifest, UpdateError> {
    verify(signed, signature_hex)?;
    let text = std::str::from_utf8(signed).map_err(|_| UpdateError::Malformed("not UTF-8"))?;
    parse_manifest(text)
}

/// Whether a manifest describes something newer than what is running.
pub fn is_newer(manifest: &Manifest) -> bool {
    manifest.version > Version::current()
}

/// Check a downloaded payload against the signed manifest.
pub fn check_download(manifest: &Manifest, bytes: &[u8]) -> Result<(), UpdateError> {
    if sha256_hex(bytes) == manifest.sha256 {
        Ok(())
    } else {
        Err(UpdateError::BadDigest)
    }
}

#[cfg(test)]
mod version_order_tests {
    use super::*;

    /// The trap a string comparison walks into: "0.9.10" sorts before
    /// "0.9.9" as text, so every installed 0.9.9 would be told it is up to
    /// date forever. Components are numbers, and this says so.
    #[test]
    fn a_two_digit_patch_is_newer_than_a_one_digit_one() {
        let older = Version::parse("0.9.9").unwrap();
        let newer = Version::parse("0.9.10").unwrap();
        assert!(newer > older, "{newer:?} should be newer than {older:?}");
        assert!(Version::parse("0.10.0").unwrap() > Version::parse("0.9.99").unwrap());
        assert!(Version::parse("1.0.0").unwrap() > Version::parse("0.99.99").unwrap());
    }

    #[test]
    fn the_same_version_is_not_newer_than_itself() {
        let v = Version::parse("0.9.10").unwrap();
        assert!(!(v > v));
        assert_eq!(v, Version::parse("0.9.10").unwrap());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    /// A deterministic key pair, so the tests do not need randomness.
    fn key_pair() -> (SigningKey, String) {
        let signing = SigningKey::from_bytes(&[7u8; 32]);
        let public = to_hex(signing.verifying_key().as_bytes());
        (signing, public)
    }

    fn manifest_text() -> &'static str {
        "# LiteCap release\n\
         version = 0.2.0\n\
         url = https://example.invalid/LiteCap-0.2.0.dmg\n\
         sha256 = 0000000000000000000000000000000000000000000000000000000000000000\n\
         notes = Adds a magnifier.\n"
    }

    #[test]
    fn versions_compare_numerically_not_alphabetically() {
        let v = |s: &str| Version::parse(s).unwrap();
        assert!(v("0.10.0") > v("0.9.9"), "10 must beat 9");
        assert!(v("1.0.0") > v("0.99.99"));
        assert!(v("1.2.3") > v("1.2.2"));
        assert_eq!(v("1.2"), v("1.2.0"));
        assert_eq!(v("1"), v("1.0.0"));
        assert_eq!(v("  2.0.1 ").to_string(), "2.0.1");
    }

    #[test]
    fn nonsense_versions_are_rejected_rather_than_guessed() {
        for bad in ["", "x", "1.2.3.4", "1.-2.0", "1.2.beta", "v1.2.3"] {
            assert_eq!(Version::parse(bad), None, "{bad:?} should not parse");
        }
    }

    #[test]
    fn hex_round_trips_and_rejects_rubbish() {
        assert_eq!(to_hex(&[0x00, 0x0f, 0xff]), "000fff");
        assert_eq!(from_hex("000FFF").unwrap(), vec![0x00, 0x0f, 0xff]);
        assert_eq!(from_hex("abc"), None, "odd length");
        assert_eq!(from_hex("zz"), None, "not hex");
    }

    #[test]
    fn a_manifest_signed_with_the_key_is_accepted() {
        let (signing, public) = key_pair();
        let body = manifest_text().as_bytes();
        let signature = to_hex(&signing.sign(body).to_bytes());

        assert_eq!(verify_with(body, &signature, &public), Ok(()));
        let manifest = parse_manifest(manifest_text()).unwrap();
        assert_eq!(manifest.version, Version::parse("0.2.0").unwrap());
        assert_eq!(manifest.url, "https://example.invalid/LiteCap-0.2.0.dmg");
        assert_eq!(manifest.notes, "Adds a magnifier.");
    }

    /// The whole point: a manifest edited in flight must not be believed.
    #[test]
    fn a_tampered_manifest_is_rejected() {
        let (signing, public) = key_pair();
        let signature = to_hex(&signing.sign(manifest_text().as_bytes()).to_bytes());

        let tampered = manifest_text().replace("example.invalid", "evil.invalid");
        assert_eq!(
            verify_with(tampered.as_bytes(), &signature, &public),
            Err(UpdateError::BadSignature)
        );
    }

    #[test]
    fn a_manifest_signed_with_the_wrong_key_is_rejected() {
        let (signing, _) = key_pair();
        let other = to_hex(
            SigningKey::from_bytes(&[9u8; 32])
                .verifying_key()
                .as_bytes(),
        );
        let signature = to_hex(&signing.sign(manifest_text().as_bytes()).to_bytes());
        assert_eq!(
            verify_with(manifest_text().as_bytes(), &signature, &other),
            Err(UpdateError::BadSignature)
        );
    }

    #[test]
    fn malformed_signatures_and_keys_do_not_panic() {
        let (_, public) = key_pair();
        assert!(matches!(
            verify_with(b"x", "not hex", &public),
            Err(UpdateError::Malformed(_))
        ));
        assert!(matches!(
            verify_with(b"x", "00", &public),
            Err(UpdateError::Malformed(_))
        ));
        assert!(matches!(
            verify_with(b"x", &"ab".repeat(64), "00"),
            Err(UpdateError::Malformed(_))
        ));
    }

    #[test]
    fn a_manifest_must_carry_every_field_and_an_https_url() {
        assert!(matches!(
            parse_manifest("url = https://x/y\nsha256 = 00"),
            Err(UpdateError::Malformed("no usable version"))
        ));
        assert!(matches!(
            parse_manifest("version = 1.0.0\nsha256 = 00"),
            Err(UpdateError::Malformed("no url"))
        ));
        assert!(matches!(
            parse_manifest("version = 1.0.0\nurl = https://x/y"),
            Err(UpdateError::Malformed("no sha256"))
        ));
        // A short digest would silently accept anything.
        assert!(matches!(
            parse_manifest("version = 1.0.0\nurl = https://x/y\nsha256 = 00"),
            Err(UpdateError::Malformed(_))
        ));
        // Plain http would let anyone on the path swap the download.
        let plain = manifest_text().replace("https://", "http://");
        assert!(matches!(
            parse_manifest(&plain),
            Err(UpdateError::Malformed("url is not https"))
        ));
    }

    #[test]
    fn the_download_is_checked_against_the_signed_digest() {
        let payload = b"pretend this is a disk image";
        let manifest = Manifest {
            version: Version::parse("9.9.9").unwrap(),
            url: "https://example.invalid/x.dmg".into(),
            sha256: sha256_hex(payload),
            notes: String::new(),
        };
        assert_eq!(check_download(&manifest, payload), Ok(()));
        assert_eq!(
            check_download(&manifest, b"something else"),
            Err(UpdateError::BadDigest)
        );
    }

    #[test]
    fn only_a_higher_version_counts_as_an_update() {
        let at = |v: &str| Manifest {
            version: Version::parse(v).unwrap(),
            url: "https://example.invalid/x.dmg".into(),
            sha256: "00".repeat(32),
            notes: String::new(),
        };
        let current = Version::current();
        assert!(!is_newer(&at(&current.to_string())), "same version");
        assert!(is_newer(&at(&format!(
            "{}.{}.{}",
            current.major,
            current.minor,
            current.patch + 1
        ))));
        assert!(!is_newer(&at("0.0.0")));
    }

    #[test]
    fn the_signature_lives_beside_the_manifest() {
        assert_eq!(
            signature_url("https://example.invalid/litecap-release.txt"),
            "https://example.invalid/litecap-release.txt.sig"
        );
    }

    /// A build with no feed compiled in must not have a code path that could
    /// fetch anything at all.
    #[test]
    fn an_unconfigured_build_refuses_before_it_reaches_the_network() {
        if !is_configured() {
            assert_eq!(
                verify(b"anything", &"ab".repeat(64)),
                Err(UpdateError::NotConfigured)
            );
        }
    }
}

#[cfg(test)]
mod schedule_tests {
    use super::*;

    #[test]
    fn the_first_check_is_not_at_launch() {
        let now = Instant::now();
        let schedule = Schedule::new(now);
        assert!(!schedule.due(now), "a check at launch is a check at the worst moment");
        assert!(schedule.next() >= now + FIRST_DELAY);
    }

    #[test]
    fn the_first_check_is_spread_but_bounded() {
        let now = Instant::now();
        let schedule = Schedule::new(now);
        assert!(schedule.next() <= now + FIRST_DELAY + SPREAD);
    }

    #[test]
    fn a_check_falls_due_and_then_waits_a_day() {
        let now = Instant::now();
        let mut schedule = Schedule::new(now);
        let first = schedule.next();
        assert!(schedule.due(first));
        schedule.checked(first);
        assert!(!schedule.due(first), "a check must not fall due twice over");
        assert!(schedule.next() >= first + INTERVAL);
        assert!(schedule.next() <= first + INTERVAL + SPREAD);
    }

    #[test]
    fn a_failed_check_does_not_retry_in_a_tight_loop() {
        // `checked` is called whatever the outcome, so this is the same code
        // path; the test states the intent, which is that being offline must
        // not turn into a request every turn of the event loop.
        let now = Instant::now();
        let mut schedule = Schedule::new(now);
        schedule.checked(now);
        assert!(schedule.next() >= now + INTERVAL);
    }
}
