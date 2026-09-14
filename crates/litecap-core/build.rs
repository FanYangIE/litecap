//! Declares the two environment variables `src/update.rs` reads with
//! `option_env!`.
//!
//! Without this, Cargo has no idea those variables affect the build and will
//! happily hand back a cached library compiled with the old feed URL or the
//! old public key — which for an updater means shipping a build that verifies
//! against a key nobody has. The script generates nothing; it only tells Cargo
//! what to watch.
fn main() {
    println!("cargo:rerun-if-env-changed=LITECAP_UPDATE_FEED");
    println!("cargo:rerun-if-env-changed=LITECAP_UPDATE_PUBLIC_KEY");
}
