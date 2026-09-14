//! Run the client's update checks against files fetched from the live feed,
//! one step at a time, so a failure names itself.
//!
//!   update_probe <manifest> <sig> <pubkey-hex> <artefact> <pretend-version>
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let (manifest, sig, key, artefact, pretend) =
        (&a[0], &a[1], &a[2], &a[3], a.get(4).cloned().unwrap_or_default());

    let signed = std::fs::read(manifest).expect("manifest");
    let signature = std::fs::read_to_string(sig).expect("sig");
    let signature = signature.trim();

    print!("1. verify signature ....... ");
    match litecap_core::update::verify_with(&signed, signature, key) {
        Ok(()) => println!("ok"),
        Err(e) => { println!("FAILED: {e}"); return; }
    }

    print!("2. parse manifest ......... ");
    let text = std::str::from_utf8(&signed).unwrap();
    let m = match litecap_core::update::parse_manifest(text) {
        Ok(m) => { println!("ok  version={} url={}", m.version, m.url); m }
        Err(e) => { println!("FAILED: {e}"); return; }
    };

    print!("3. newer than {pretend:<10} ");
    match litecap_core::update::Version::parse(&pretend) {
        Some(v) => println!("{}", if m.version > v { "yes" } else { "NO — would report up to date" }),
        None => println!("(could not parse the pretend version)"),
    }

    print!("4. artefact digest ........ ");
    let bytes = std::fs::read(artefact).expect("artefact");
    match litecap_core::update::check_download(&m, &bytes) {
        Ok(()) => println!("ok  ({} bytes)", bytes.len()),
        Err(e) => println!("FAILED: {e}"),
    }
}
