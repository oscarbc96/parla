use components::onboarding::OnboardingStep;
use gpui::TestAppContext;
use parla_web::{BootConfig, WebRoot};

use crate::support::{fake, flow, no_eraser, starter};

fn init(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::add_catalog(cx, parla_web::catalog());
    });
}

#[gpui::test]
fn embedded_starts_on_the_welcome_screen_for_its_server(cx: &mut TestAppContext) {
    init(cx);
    let config = BootConfig::from_page(
        Some("embedded"),
        "https://chat.example.com/app/",
        "https://chat.example.com",
    )
    .unwrap();
    let (root, cx) = cx.add_window_view(|window, cx| {
        WebRoot::new(
            config,
            flow(Default::default()),
            starter(Ok(fake())),
            no_eraser(),
            window,
            cx,
        )
    });
    root.read_with(cx, |r, cx| {
        assert_eq!(r.onboarding().read(cx).step(), OnboardingStep::Welcome);
        assert_eq!(r.sign_in_label(cx), "Sign in to chat.example.com");
    });
}

#[gpui::test]
fn the_site_asks_for_a_server_address(cx: &mut TestAppContext) {
    init(cx);
    let config = BootConfig::from_page(Some("site"), "/app/", "https://parla.example.org").unwrap();
    let (root, cx) = cx.add_window_view(|window, cx| {
        WebRoot::new(
            config,
            flow(Default::default()),
            starter(Ok(fake())),
            no_eraser(),
            window,
            cx,
        )
    });
    root.read_with(cx, |r, cx| {
        assert_eq!(r.sign_in_label(cx), "Sign in");
        assert!(r.asks_for_server());
    });
}
