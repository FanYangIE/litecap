//! Embed the Windows icon and version information into the executable.
//!
//! Without this the app is a blank page in Explorer, the taskbar and Alt-Tab.
//! The tray icon has always been drawn at runtime from `litecap_core::icon`;
//! this is the other one, the one the shell reads out of the PE resources
//! before the process ever starts.
//!
//! `windres` is called directly rather than through a crate: the toolchain
//! already ships it (it is how the mingw target links at all), and one
//! `Command` is smaller than a dependency.

use std::path::PathBuf;
use std::process::Command;

fn main() {
    let target = std::env::var("TARGET").unwrap_or_default();
    if !target.contains("windows") {
        return;
    }
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let icon = manifest.join("litecap.ico");
    println!("cargo:rerun-if-changed=litecap.ico");
    println!("cargo:rerun-if-changed=build.rs");
    if !icon.exists() {
        // Not fatal: a build without the icon is still a working build, and
        // saying so beats failing on a machine that has not run make_ico yet.
        println!(
            "cargo:warning=litecap.ico is missing; the executable will have no icon. \
             Run: cargo run --release --example make_ico -- crates/litecap-app/litecap.ico"
        );
        return;
    }

    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".into());
    let comma: Vec<&str> = version.split('.').collect();
    let (major, minor, patch) = (
        comma.first().copied().unwrap_or("0"),
        comma.get(1).copied().unwrap_or("0"),
        comma.get(2).copied().unwrap_or("0"),
    );

    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());

    // An application manifest, for one reason: `TaskDialogIndirect` is in
    // comctl32 version 6, and a process that has not declared a dependency on
    // it gets version 5, where the function does not exist. The confirmation
    // dialog would silently fall back to a MessageBox whose buttons say Yes
    // and No in whatever language Windows is in.
    //
    // Deliberately *no* `dpiAware` element: LiteCap sets per-monitor-v2
    // awareness at startup with `SetProcessDpiAwarenessContext`, and a
    // manifest that has already settled the question makes that call fail.
    let manifest_path = out.join("litecap.manifest");
    std::fs::write(
        &manifest_path,
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity type="win32" name="LiteCap" version="1.0.0.0" processorArchitecture="*"/>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls"
                        version="6.0.0.0" processorArchitecture="*"
                        publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
</assembly>
"#,
    )
    .expect("write manifest");

    let rc_path = out.join("litecap.rc");
    // `1` is the lowest resource id, and the shell shows the lowest-numbered
    // icon as the file's icon; anything else here would be ignored.
    let rc = format!(
        r#"1 ICON "{icon}"
1 24 "{manifest}"

1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
FILEOS 0x4
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "FileDescription", "LiteCap"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "litecap"
      VALUE "OriginalFilename", "litecap.exe"
      VALUE "ProductName", "LiteCap"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#,
        // windres reads this as a C string, where a backslash escapes.
        icon = icon.display().to_string().replace('\\', "\\\\"),
        manifest = manifest_path.display().to_string().replace('\\', "\\\\"),
    );
    std::fs::write(&rc_path, rc).expect("write .rc");

    let object = out.join("litecap-resources.o");
    let windres = if target.contains("gnu") {
        format!(
            "{}-windres",
            target.replace("x86_64-pc-windows-gnu", "x86_64-w64-mingw32")
        )
    } else {
        // The MSVC toolchain uses rc.exe and links resources itself; nothing
        // to do from here.
        return;
    };

    match Command::new(&windres)
        .arg("-i")
        .arg(&rc_path)
        .arg("-o")
        .arg(&object)
        .status()
    {
        Ok(status) if status.success() => {
            println!("cargo:rustc-link-arg-bins={}", object.display());
            // Examples too, so a probe that stands in for the application is
            // linked the same way it is. Without this the manifest is absent
            // from examples, `TaskDialogIndirect` falls back, and a test of
            // the dialog reports on a code path the real binary never takes.
            println!("cargo:rustc-link-arg-examples={}", object.display());
        }
        Ok(status) => {
            println!("cargo:warning={windres} failed ({status}); the executable will have no icon");
        }
        Err(e) => {
            println!("cargo:warning={windres} could not be run ({e}); no icon will be embedded");
        }
    }
}
