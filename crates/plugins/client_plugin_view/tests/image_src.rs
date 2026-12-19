//! Rule 10 for `view:<key>` image sources: bytes the plugin set with
//! `ui.set-image`.

use client_plugin_view::*;

fn image(src: &str) -> ViewTree {
    ViewTree {
        nodes: vec![Node {
            id: None,
            parent: None,
            kind: NodeKind::Image(ImageBlock {
                src: src.to_owned(),
                alt: "Scene".to_owned(),
                width: None,
                height: None,
            }),
        }],
        header: None,
    }
}

#[test]
fn a_view_source_with_a_good_key_passes() {
    for key in ["a", "scene-1", "0", &"k".repeat(32)] {
        validate(&image(&format!("view:{key}"))).unwrap_or_else(|e| panic!("{key}: {e:?}"));
    }
}

#[test]
fn a_view_source_with_a_bad_key_is_rule_10() {
    for key in ["", "A", "a_b", "a b", "a/b", "a.png", "é", &"k".repeat(33)] {
        let err = validate(&image(&format!("view:{key}"))).unwrap_err();
        assert!(format!("{err:?}").contains("10"), "{key}: {err:?}");
    }
}

#[test]
fn the_key_syntax_is_one_function() {
    assert!(valid_image_key("scene-1"));
    assert!(!valid_image_key(""));
    assert!(!valid_image_key("Scene"));
    assert!(!valid_image_key(&"k".repeat(33)));
}
