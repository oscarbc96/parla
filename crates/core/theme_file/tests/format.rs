use theme_file::{Appearance, parse_color, parse_family};

#[test]
fn comments_and_trailing_commas_parse() {
    let family = parse_family(
        br##"{ "themes": [ // c
            { "name": "T", "appearance": "dark", "style": { "text": "#fff", }, }, ], }"##,
    )
    .unwrap();
    assert_eq!(family.themes[0].name, "T");
    assert_eq!(family.themes[0].appearance, Appearance::Dark);
    assert_eq!(family.themes[0].style["text"], "#fff");
}

#[test]
fn a_file_of_another_shape_is_an_error() {
    assert!(parse_family(b"not json").is_err());
    assert!(parse_family(br#"{ "themes": [ { "name": "T" } ] }"#).is_err());
}

#[test]
fn every_hex_form_reads_as_rrggbbaa() {
    assert_eq!(parse_color("#f00"), Some(0xff0000ff));
    assert_eq!(parse_color("#f008"), Some(0xff000088));
    assert_eq!(parse_color("#ff0000"), Some(0xff0000ff));
    assert_eq!(parse_color("#ff000080"), Some(0xff000080));
    for bad in ["ff0000", "#", "#12345", "#gggggg", "#+1234567", "#ñññ"] {
        assert_eq!(parse_color(bad), None, "{bad}");
    }
}
