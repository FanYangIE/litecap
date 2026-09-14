//! Local device transfer — **interface only, deliberately not implemented**.
//!
//! The product brief reserves room for an optional "send this to my phone on
//! the same network" feature. Nothing in this module opens a socket, resolves
//! a name, or links a networking dependency, and nothing in LiteCap calls it. It
//! exists so the eventual feature is an implementation of a stated contract
//! rather than a redesign of the capture path, and so the invariants that
//! protect the current privacy promise are written down next to the code they
//! constrain.
//!
//! Invariants any future implementation must keep:
//!
//! 1. **Off by default.** [`TransferSettings::default`] is disabled; the core
//!    capture path must run without ever constructing a transport.
//! 2. **No implicit network access.** A disabled transport may not resolve,
//!    listen, broadcast, or dial. Enabling is an explicit, per-install user
//!    action.
//! 3. **No account, no cloud, no relay.** Pairing is local (QR code carrying a
//!    public key and a LAN address); there is no server to fall back to.
//! 4. **No history.** Transfers are one-shot; LiteCap keeps no log of what was
//!    sent, to whom, or when.
//! 5. **No home-grown cryptography.** A future implementation uses an audited
//!    library (e.g. Noise/TLS via `rustls`), never a hand-rolled protocol.
//!
//! See `docs/ARCHITECTURE.md` for the reasoning behind these.

use std::fmt;

/// A device the user has explicitly paired with, over the LAN.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairedDevice {
    /// Stable local identifier; not derived from any account.
    pub id: String,
    /// Name the user gave the device.
    pub label: String,
}

/// What may be sent. Deliberately small: this is not a chat client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Payload {
    /// A PNG image, already encoded.
    Png(Vec<u8>),
    /// UTF-8 text.
    Text(String),
    /// A file the user picked explicitly.
    File { name: String, bytes: Vec<u8> },
}

/// User-controlled settings for the feature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferSettings {
    /// Master switch. **Default: off.**
    pub enabled: bool,
    /// Ask before every send, even to a paired device.
    pub confirm_each_send: bool,
}

impl Default for TransferSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            confirm_each_send: true,
        }
    }
}

#[derive(Debug)]
pub enum TransferError {
    /// The feature has not been implemented yet.
    NotImplemented,
    /// The user has not turned the feature on.
    Disabled,
    /// The device is not paired, or is not reachable on this network.
    Unreachable,
}

impl fmt::Display for TransferError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TransferError::NotImplemented => write!(f, "local transfer is not implemented"),
            TransferError::Disabled => write!(f, "local transfer is disabled"),
            TransferError::Unreachable => write!(f, "device is not reachable on this network"),
        }
    }
}

impl std::error::Error for TransferError {}

/// The contract a future LAN transport must satisfy.
pub trait Transport {
    fn paired_devices(&self) -> Result<Vec<PairedDevice>, TransferError>;
    fn send(&self, device: &PairedDevice, payload: Payload) -> Result<(), TransferError>;
}

/// The only transport that exists today: one that does nothing at all.
///
/// Having a concrete no-op keeps call sites honest — a caller cannot
/// accidentally "work" against an unimplemented backend.
pub struct DisabledTransport;

impl Transport for DisabledTransport {
    fn paired_devices(&self) -> Result<Vec<PairedDevice>, TransferError> {
        Err(TransferError::NotImplemented)
    }
    fn send(&self, _: &PairedDevice, _: Payload) -> Result<(), TransferError> {
        Err(TransferError::NotImplemented)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfer_is_off_by_default() {
        let s = TransferSettings::default();
        assert!(!s.enabled);
        assert!(s.confirm_each_send);
    }

    #[test]
    fn the_only_transport_refuses_to_do_anything() {
        let t = DisabledTransport;
        assert!(matches!(
            t.paired_devices(),
            Err(TransferError::NotImplemented)
        ));
        assert!(matches!(
            t.send(
                &PairedDevice {
                    id: "x".into(),
                    label: "phone".into()
                },
                Payload::Text("hi".into())
            ),
            Err(TransferError::NotImplemented)
        ));
    }
}
