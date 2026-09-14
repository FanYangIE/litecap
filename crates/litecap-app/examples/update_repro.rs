//! Walk the real update path — fetch, verify, download, install — and say
//! which step fails. Meant to be run from inside a *copy* of an installed
//! bundle, so the swap happens to the copy and not to /Applications.

fn main() {
    let backend = litecap_platform::backend();
    let feed = match litecap_core::update::FEED_URL {
        Some(f) => f,
        None => { println!("no feed compiled in"); return; }
    };
    println!("feed: {feed}");

    macro_rules! step {
        ($label:expr, $body:expr) => {{
            print!("{:<28}", $label);
            match $body {
                Ok(v) => { println!("ok"); v }
                Err(e) => { println!("FAILED: {e}"); return; }
            }
        }};
    }

    let manifest_bytes = step!("1 fetch manifest", backend.fetch(feed));
    let sig = step!(
        "2 fetch signature",
        backend.fetch(&litecap_core::update::signature_url(feed))
    );
    let sig = String::from_utf8_lossy(&sig).trim().to_string();
    let manifest = step!(
        "3 verify + parse",
        litecap_core::update::read_manifest(&manifest_bytes, &sig)
    );
    println!("   -> version {} at {}", manifest.version, manifest.url);
    println!(
        "   -> newer than {}? {}",
        litecap_core::update::Version::current(),
        litecap_core::update::is_newer(&manifest)
    );
    let image = step!("4 download artefact", backend.fetch(&manifest.url));
    println!("   -> {} bytes", image.len());
    step!(
        "5 digest matches",
        litecap_core::update::check_download(&manifest, &image)
    );
    step!(
        "6 install",
        backend.install_update(&image, &manifest.version.to_string())
    );
    println!("installed; the app would relaunch here");
}
