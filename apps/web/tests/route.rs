use parla_web::Route;

#[test]
fn empty_fragments_are_home() {
    for f in ["", "#", "#/", "/", "#/w", "#/nonsense"] {
        assert_eq!(Route::from_fragment(f), Route::Home, "{f:?}");
    }
}

#[test]
fn a_workspace_and_a_conversation() {
    assert_eq!(
        Route::from_fragment("#/w/acme"),
        Route::Workspace { ws: "acme".into() }
    );
    assert_eq!(
        Route::from_fragment("#/w/acme/c/C123"),
        Route::Conversation {
            ws: "acme".into(),
            conv: "C123".into()
        }
    );
}

#[test]
fn the_hash_sign_is_optional_and_a_trailing_slash_ignored() {
    assert_eq!(
        Route::from_fragment("/w/acme/c/C1/"),
        Route::from_fragment("#/w/acme/c/C1")
    );
}

#[test]
fn ids_are_percent_decoded_and_encoded_back() {
    let r = Route::from_fragment("#/w/a%20b/c/x%2Fy");
    assert_eq!(
        r,
        Route::Conversation {
            ws: "a b".into(),
            conv: "x/y".into()
        }
    );
    assert_eq!(r.to_fragment(), "#/w/a%20b/c/x%2Fy");
}

#[test]
fn round_trips() {
    for r in [
        Route::Home,
        Route::Workspace { ws: "w1".into() },
        Route::Conversation {
            ws: "w1".into(),
            conv: "c1".into(),
        },
    ] {
        assert_eq!(Route::from_fragment(&r.to_fragment()), r);
    }
}

#[test]
fn a_conversation_without_a_workspace_is_home() {
    assert_eq!(Route::from_fragment("#/c/C1"), Route::Home);
    assert_eq!(Route::from_fragment("#/w//c/C1"), Route::Home);
}

#[test]
fn extra_segments_are_not_a_route() {
    assert_eq!(Route::from_fragment("#/w/a/c/b/extra"), Route::Home);
}
