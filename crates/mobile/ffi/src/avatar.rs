//! The colour behind a person's or workspace's initials.

/// The avatar fill of `name` (the name shown next to it) as opaque
/// `0xAARRGGBB`, the colour the desktop draws for that name.
#[uniffi::export]
pub fn person_color(name: String, high_contrast: bool) -> u32 {
    domain::avatar_argb(&name, high_contrast)
}
