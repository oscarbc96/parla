use domain::code_fence::{language_id, split};

#[test]
fn a_known_tag_on_the_fence_line_is_split_off() {
    assert_eq!(split("json\n{}\n"), (Some("json"), "{}\n"));
    assert_eq!(split("JS\nlet x;"), (Some("javascript"), "let x;"));
    assert_eq!(split("c++\nint x;"), (Some("cpp"), "int x;"));
    assert_eq!(split("sh \nls"), (Some("shell"), "ls"));
}

#[test]
fn anything_else_stays_code() {
    for code in [
        "\njson\n{}",
        "hello\nworld",
        "json",
        "json\n",
        "let x = 1;\n",
    ] {
        assert_eq!(split(code), (None, code), "{code:?}");
    }
}

#[test]
fn aliases_name_one_language() {
    for (alias, id) in [
        ("rs", "rust"),
        ("py", "python"),
        ("yml", "yaml"),
        ("kt", "kotlin"),
    ] {
        assert_eq!(language_id(alias), Some(id));
    }
    assert_eq!(language_id("nope"), None);
}
