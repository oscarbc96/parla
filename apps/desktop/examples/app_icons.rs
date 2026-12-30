//! Renders the app icon at every macOS icon size with resvg: the dark plate
//! (`assets/brand/logo-dark.svg`, the packaged icon) to
//! `assets/icons/app/icon-<px>.png`, and the light plate
//! (`assets/brand/logo-light.svg`) to `assets/icons/app/light/icon-<px>.png`.
//! Then packs the dark PNGs up to 256 px into `assets/icons/app/icon.ico`, the
//! Windows app and installer icon, and the light PNGs into
//! `assets/icons/app/icon-light.ico` (the light variant of the App icon
//! setting; the app renders its window icons itself, so this file is the
//! shipped asset for the light choice). Run it with `mise run assets:icons`.
//!
//! It also writes the Icon Composer source `assets/icons/app/Parla.icon`: the
//! light logo without its background plate as `Assets/mark-light.svg` and its
//! plate colour as the default fill, the dark logo as `Assets/mark.svg` and its
//! plate colour for the dark appearance. Then, on macOS with `xcrun actool`, compiles it to
//! `assets/icons/app/Assets.car`, which macOS 26 needs to draw the icon without
//! a grey frame. Elsewhere the committed `Assets.car` is left as it is.
//!
//! Last comes the icon of a running call, for the helper app in
//! `crates/desktop/call_dock`: the same logo with a phone on a green badge in
//! its corner, as `assets/icons/call/ParlaCall.icon`, its `Assets.car` and
//! `ParlaCall.icns` (the fallback for older macOS).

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

/// The sizes of the Windows icon: the shell's small and large icons and the
/// 256 px tile (ICO stores 256 as 0 and nothing larger).
const ICO_SIZES: [u32; 5] = [16, 32, 64, 128, 256];

/// An ICO file of PNG entries (read by Windows Vista and later): the header,
/// one directory entry per image, then the PNGs as they are.
fn ico(pngs: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&(pngs.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * pngs.len();
    for (px, png) in pngs {
        let side = if *px >= 256 { 0 } else { *px as u8 };
        out.extend_from_slice(&[side, side, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(png.len() as u32).to_le_bytes());
        out.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += png.len();
    }
    for (_, png) in pngs {
        out.extend_from_slice(png);
    }
    out
}

/// The background plate line of the logo, which Icon Composer draws itself.
fn is_bg_line(line: &str) -> bool {
    line.contains("class=\"bg\"")
}

/// The logo without its background plate, one `\n` per line.
fn mark_svg(logo: &str) -> String {
    logo.lines()
        .filter(|l| !is_bg_line(l))
        .map(|l| format!("{l}\n"))
        .collect()
}

/// The plate colour of the logo (`#rrggbb` on its `bg` line) as the
/// `srgb:r,g,b,1.00000` fill Icon Composer reads.
fn plate_fill(logo: &str) -> String {
    let line = logo.lines().find(|l| is_bg_line(l)).expect("bg rect");
    let hex = line
        .split("fill=\"#")
        .nth(1)
        .and_then(|r| r.get(..6))
        .expect("bg fill");
    let c = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).expect("hex") as f32 / 255.0;
    format!("srgb:{:.5},{:.5},{:.5},1.00000", c(0), c(2), c(4))
}

/// `icon.json` of the Icon Composer bundle: one flat layer on the plate colour,
/// no glass, shadow or translucency, for macOS only. The light plate is the
/// default appearance and the dark plate the `dark` one.
fn icon_json(light_fill: &str, dark_fill: &str) -> String {
    format!(
        r#"{{
  "fill-specializations" : [
    {{ "value" : {{ "solid" : "{light_fill}" }} }},
    {{ "appearance" : "dark", "value" : {{ "solid" : "{dark_fill}" }} }}
  ],
  "groups" : [
    {{
      "layers" : [
        {{
          "glass" : false,
          "image-name-specializations" : [
            {{ "value" : "mark-light.svg" }},
            {{ "appearance" : "dark", "value" : "mark.svg" }}
          ],
          "name" : "mark"
        }}
      ],
      "shadow" : {{ "kind" : "none", "opacity" : 0 }},
      "translucency" : {{ "enabled" : false, "value" : 0 }}
    }}
  ],
  "supported-platforms" : {{ "squares" : [ "macOS" ] }}
}}
"#
    )
}

/// The `d` of the phone icon the call bar uses.
fn phone_path(root: &Path) -> String {
    let svg = std::fs::read_to_string(root.join("assets/icons/ui/phone.svg")).expect("phone");
    let d = svg.split(" d=\"").nth(1).and_then(|r| r.split('"').next());
    d.expect("phone path").to_string()
}

/// The `$value` of a step of a colour ramp in the design tokens. The disc is
/// green, the ramp of `status.success`.
fn color(root: &Path, scale: &str, step: &str) -> String {
    let text = std::fs::read_to_string(root.join("docs/design/parla.tokens.json")).expect("tokens");
    let tokens: serde_json::Value = serde_json::from_str(&text).expect("tokens json");
    let value = tokens["color"][scale][step]["$value"].as_str();
    value.expect("colour token").to_string()
}

/// The logo with a call badge in its lower right corner: a green disc, cut out
/// of the logo by a ring in the plate's colour, and a filled phone in `phone`.
fn call_logo(logo: &str, disc: &str, phone: &str, path: &str) -> String {
    let plate = logo.lines().find(|l| is_bg_line(l)).expect("bg rect");
    let plate = plate
        .split("fill=\"")
        .nth(1)
        .and_then(|r| r.split('"').next());
    let plate = plate.expect("bg fill");
    let badge = format!(
        r#"<circle cx="712" cy="712" r="256" fill="{plate}"/>
<circle cx="712" cy="712" r="216" fill="{disc}"/>
<path transform="translate(712 712) scale(12.5) translate(-12 -12.25)" fill="{phone}" stroke="{phone}" stroke-width="1.75" stroke-linejoin="round" d="{path}"/>
</svg>
"#
    );
    logo.replace("</svg>", badge.trim_end()) + if logo.ends_with('\n') { "" } else { "\n" }
}

/// The icon of a running call.
fn call_icon(root: &Path, dark: &str, light: &str) {
    let dir = root.join("assets/icons/call");
    std::fs::create_dir_all(&dir).expect("create the call icon directory");
    let phone = phone_path(root);
    let dark = call_logo(
        dark,
        &color(root, "green", "400"),
        &color(root, "slate", "900"),
        &phone,
    );
    let light = call_logo(
        light,
        &color(root, "green", "700"),
        &color(root, "sand", "0"),
        &phone,
    );
    icon_bundle(&dir, "ParlaCall", &dark, &light);
}

/// Writes `<name>.icon` in `dir` and compiles its `Assets.car` when `xcrun
/// actool` exists. actool's own `.icns` fallback is kept for the call icon only:
/// the packager makes the app's from the PNGs above.
fn icon_bundle(dir: &Path, name: &str, dark: &str, light: &str) {
    let bundle = dir.join(format!("{name}.icon"));
    std::fs::create_dir_all(bundle.join("Assets")).expect("create the icon bundle");
    std::fs::write(bundle.join("Assets/mark.svg"), mark_svg(dark)).expect("write mark.svg");
    std::fs::write(bundle.join("Assets/mark-light.svg"), mark_svg(light))
        .expect("write mark-light.svg");
    std::fs::write(
        bundle.join("icon.json"),
        icon_json(&plate_fill(light), &plate_fill(dark)),
    )
    .expect("write icon.json");
    println!("wrote {}", bundle.display());

    let have_actool = cfg!(target_os = "macos")
        && std::process::Command::new("xcrun")
            .args(["--find", "actool"])
            .output()
            .is_ok_and(|o| o.status.success());
    if !have_actool {
        println!("Assets.car was not refreshed: it needs macOS with Xcode (xcrun actool)");
        return;
    }
    let out = std::env::temp_dir().join(format!("parla-actool-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).expect("create the actool output directory");
    let status = std::process::Command::new("xcrun")
        .arg("actool")
        .arg(&bundle)
        .arg("--compile")
        .arg(&out)
        .args(["--app-icon", name, "--platform", "macosx"])
        .args([
            "--target-device",
            "mac",
            "--minimum-deployment-target",
            "11.0",
        ])
        .arg("--output-partial-info-plist")
        .arg(out.join("partial.plist"))
        .status()
        .expect("run actool");
    assert!(status.success(), "actool failed");
    let car = dir.join("Assets.car");
    std::fs::copy(out.join("Assets.car"), &car).expect("copy Assets.car");
    if name == "ParlaCall" {
        let file = "ParlaCall.icns";
        std::fs::copy(out.join(file), dir.join(file)).expect("copy the .icns");
    }
    let _ = std::fs::remove_dir_all(&out);
    println!("wrote {}", car.display());
}

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for (svg_path, out_dir) in VARIANTS {
        let svg = std::fs::read(root.join(svg_path)).expect("read the logo svg");
        let tree = resvg::usvg::Tree::from_data(
            &svg,
            &resvg::usvg::Options::default(),
            &resvg::usvg::Resolvers::default(),
        )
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
    let dir = root.join("assets/icons/app");
    for (png_dir, name) in [
        (dir.clone(), "icon.ico"),
        (dir.join("light"), "icon-light.ico"),
    ] {
        let pngs: Vec<(u32, Vec<u8>)> = ICO_SIZES
            .iter()
            .map(|px| {
                (
                    *px,
                    std::fs::read(png_dir.join(file_name(*px))).expect("read png"),
                )
            })
            .collect();
        let out = dir.join(name);
        std::fs::write(&out, ico(&pngs)).expect("write ico");
        println!("wrote {}", out.display());
    }
    let logo = |name: &str| std::fs::read_to_string(root.join("assets/brand").join(name));
    let dark = logo("logo-dark.svg").expect("logo");
    let light = logo("logo-light.svg").expect("logo");
    icon_bundle(&dir, "Parla", &dark, &light);
    call_icon(&root, &dark, &light);
}
