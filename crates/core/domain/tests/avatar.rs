use domain::{avatar_argb, avatar_hue};

#[test]
fn the_hue_is_a_stable_name_hash() {
    // FNV-1a of the name, mod 360: what the desktop has always drawn.
    assert_eq!(avatar_hue(""), (0x811c_9dc5_u32 % 360) as f32 / 360.0);
    assert_eq!(avatar_hue("a"), (0xe40c_292c_u32 % 360) as f32 / 360.0);
    assert_ne!(avatar_hue("Ann Lee"), avatar_hue("Bo Park"));
}

#[test]
fn the_colour_is_opaque_and_darker_in_high_contrast() {
    let sum = |c: u32| ((c >> 16) & 0xFF) + ((c >> 8) & 0xFF) + (c & 0xFF);
    for name in ["Ann Lee", "Bo Park", "Example Workspace", ""] {
        let (normal, high) = (avatar_argb(name, false), avatar_argb(name, true));
        assert_eq!(normal >> 24, 0xFF);
        assert_eq!(high >> 24, 0xFF);
        assert!(sum(high) < sum(normal), "{name}");
    }
}
