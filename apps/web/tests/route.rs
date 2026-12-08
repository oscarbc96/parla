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

#[test]
fn a_message_route_names_the_conversation_and_the_message() {
    let r = Route::from_fragment("#/w/acme/c/C1/m/1700000000.000100");
    assert_eq!(
        r,
        Route::Message {
            ws: "acme".into(),
            conv: "C1".into(),
            ts: "1700000000.000100".into()
        }
    );
    assert_eq!(r.to_fragment(), "#/w/acme/c/C1/m/1700000000.000100");
    assert_eq!(Route::from_fragment(&r.to_fragment()), r);
}

#[test]
fn a_message_route_without_a_message_is_not_one() {
    assert_eq!(Route::from_fragment("#/w/acme/c/C1/m"), Route::Home);
    assert_eq!(Route::from_fragment("#/w/acme/c/C1/m/"), Route::Home);
}

#[test]
fn a_link_into_this_app_is_a_route() {
    let app = "https://chat.example.com/app/";
    assert_eq!(
        Route::from_app_link(app, "https://chat.example.com/app/#/w/acme/c/C1/m/5.000001"),
        Some(Route::Message {
            ws: "acme".into(),
            conv: "C1".into(),
            ts: "5.000001".into()
        })
    );
    assert_eq!(
        Route::from_app_link(app, "https://chat.example.com/app/#/w/acme/c/C1"),
        Some(Route::Conversation {
            ws: "acme".into(),
            conv: "C1".into()
        })
    );
}

#[test]
fn other_links_are_not_routes() {
    let app = "https://chat.example.com/app/";
    for l in [
        "https://evil.example.com/app/#/w/acme/c/C1/m/5.000001",
        "https://chat.example.com/other/#/w/acme/c/C1",
        "https://chat.example.com/app/",
        "https://chat.example.com/app/#/",
        "https://chat.example.com/app/#/w/acme",
        "https://chat.example.com.evil.net/app/#/w/acme/c/C1",
        "javascript:alert(1)",
    ] {
        assert_eq!(Route::from_app_link(app, l), None, "{l}");
    }
}
