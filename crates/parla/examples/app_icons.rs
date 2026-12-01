//! Renders the app icon at every macOS icon size with resvg: the dark plate
//! (`assets/brand/logo-dark.svg`, the packaged icon) to
//! `assets/icons/app/icon-<px>.png`, and the light plate
//! (`assets/brand/logo-light.svg`) to `assets/icons/app/light/icon-<px>.png`.
//! Run it with `mise run assets:icons`.

use std::path::Path;

/// Every slot of a macOS `.icns`: 16, 32, 64 (32@2x), 128, 256, 512 and 1024
/// (512@2x), each rendered from the vector source rather than scaled.
const SIZES: [u32; 7] = [16, 32, 64, 128, 256, 512, 1024];

/// The file a size is written to. 1024 px is the 512 px slot at @2x: the
/// packager reads density from the name and has no plain 1024 slot.
fn file_name(px: u32) -> String {
    if px == 1024 {
        "icon-512@2x.png".to_string()
    } else {
        format!("icon-{px}.png")
    }
}

/// (source SVG, output directory), relative to the repository root.
const VARIANTS: [(&str, &str); 2] = [
    ("assets/brand/logo-dark.svg", "assets/icons/app"),
    ("assets/brand/logo-light.svg", "assets/icons/app/light"),
];

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for (svg_path, out_dir) in VARIANTS {
        let svg = std::fs::read(root.join(svg_path)).expect("read the logo svg");
        let tree = resvg::usvg::Tree::from_data(&svg, &resvg::usvg::Options::default())
            .expect("parse the logo svg");
        let out_dir = root.join(out_dir);
        std::fs::create_dir_all(&out_dir).expect("create the icon directory");
        for px in SIZES {
            let mut pixmap = resvg::tiny_skia::Pixmap::new(px, px).expect("pixmap");
            let scale = px as f32 / tree.size().width();
            resvg::render(
                &tree,
                resvg::tiny_skia::Transform::from_scale(scale, scale),
                &mut pixmap.as_mut(),
            );
            let out = out_dir.join(file_name(px));
            pixmap.save_png(&out).expect("write png");
            println!("wrote {}", out.display());
        }
    }
}
