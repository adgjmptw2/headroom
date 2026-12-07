//! Embeds the Windows application manifest, and turns the tools' logos into bitmaps.
//!
//! The manifest's "supported OS" entries (Windows 8 and later) are what let the tray put a per-pixel-alpha widget
//! inside the taskbar: Windows refuses layered child windows to programs without them. The code page stays the
//! system's, so nothing else about text handling changes.
//!
//! The logos (`assets/logos/*.svg`) are drawn here, at build time, into 96×96 premultiplied RGBA one after another
//! (`$OUT_DIR/logos.bin`); the tray shrinks them to the size it needs. No SVG code ships in the program.

use std::path::PathBuf;

/// The order `src/bin/headroom-tray/logo.rs` reads them in.
const LOGOS: [&str; 4] = ["claude", "openai", "gemini", "opencode"];
const MASTER: u32 = 96;

fn main() {
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        use embed_manifest::manifest::ActiveCodePage;
        embed_manifest::embed_manifest(
            embed_manifest::new_manifest("Headroom").active_code_page(ActiveCodePage::System),
        )
        .expect("embed the Windows manifest");
    }
    logos();
    println!("cargo:rerun-if-changed=build.rs");
}

fn logos() {
    use resvg::{tiny_skia, usvg};
    let mut out = Vec::with_capacity(LOGOS.len() * (MASTER * MASTER * 4) as usize);
    for name in LOGOS {
        let path = format!("assets/logos/{name}.svg");
        println!("cargo:rerun-if-changed={path}");
        let data = std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        let tree = usvg::Tree::from_data(&data, &usvg::Options::default()).unwrap_or_else(|e| panic!("{path}: {e}"));
        let mut pixmap = tiny_skia::Pixmap::new(MASTER, MASTER).expect("a 96×96 pixmap");
        let size = tree.size();
        let scale = tiny_skia::Transform::from_scale(MASTER as f32 / size.width(), MASTER as f32 / size.height());
        resvg::render(&tree, scale, &mut pixmap.as_mut());
        out.extend_from_slice(pixmap.data());
    }
    let dest = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("logos.bin");
    std::fs::write(&dest, out).unwrap_or_else(|e| panic!("{}: {e}", dest.display()));
}
