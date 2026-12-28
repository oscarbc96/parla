use parla_ffi::person_color;

#[test]
fn phones_get_the_colour_the_desktop_draws() {
    for name in ["Ann Lee", "Bo Park", "Example Workspace"] {
        for high_contrast in [false, true] {
            assert_eq!(
                person_color(name.to_owned(), high_contrast),
                domain::avatar_argb(name, high_contrast),
            );
        }
    }
}
