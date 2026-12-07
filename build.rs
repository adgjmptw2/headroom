//! Embeds the Windows application manifest. Its "supported OS" entries (Windows 8 and later) are what let the tray
//! put a per-pixel-alpha widget inside the taskbar: Windows refuses layered child windows to programs without them.
//! The code page stays the system's, so nothing else about text handling changes.

fn main() {
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        use embed_manifest::manifest::ActiveCodePage;
        embed_manifest::embed_manifest(
            embed_manifest::new_manifest("Headroom").active_code_page(ActiveCodePage::System),
        )
        .expect("embed the Windows manifest");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
