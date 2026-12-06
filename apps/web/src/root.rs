//! The root view: the first-run look of the desktop app (Welcome, the provider
//! step and the sign-in screen from `components`) with the web sign-in behind it.

use std::rc::Rc;

use components::onboarding::{Onboarding, ProviderCard};
use components::sign_in::{Capability, SignInScreen};
use gpui::{Context, Entity, IntoElement, Render, Window, div, prelude::*};
use themes::ActiveTheme;

use crate::config::BootConfig;
use crate::route::Route;
use crate::sign_in::WebSignIn;

pub struct WebRoot {
    onboarding: Entity<Onboarding>,
    sign_in: Rc<WebSignIn>,
    route: Route,
}

impl WebRoot {
    pub fn new(config: BootConfig, cx: &mut Context<Self>) -> Self {
        let sign_in = WebSignIn::new(&config);
        let screen = cx.new(|cx| SignInScreen::new(sign_in.clone(), cx));
        let provider = ProviderCard {
            name: components::sign_in::SignIn::provider_name(&*sign_in),
            description: components::sign_in::SignIn::provider_description(&*sign_in),
            capabilities: &[Capability::Messages],
        };
        let onboarding = cx.new(|cx| Onboarding::new(vec![provider], screen, cx));
        Self {
            onboarding,
            sign_in,
            route: Route::Home,
        }
    }

    pub fn onboarding(&self) -> &Entity<Onboarding> {
        &self.onboarding
    }

    /// Whether the user types the server address (the site copy).
    pub fn asks_for_server(&self) -> bool {
        self.sign_in.asks_for_server()
    }

    /// The label of the sign-in button the screen shows, in the current language.
    pub fn sign_in_label(&self, cx: &gpui::App) -> String {
        let loc = i18n::gpui::localizer(cx);
        components::sign_in::SignIn::options(&*self.sign_in)
            .first()
            .map(|o| o.label.resolve(&loc))
            .unwrap_or_default()
    }

    pub fn route(&self) -> &Route {
        &self.route
    }

    /// Follows the address bar.
    pub fn set_route(&mut self, route: Route, cx: &mut Context<Self>) {
        if self.route != route {
            self.route = route;
            cx.notify();
        }
    }
}

impl Render for WebRoot {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = *cx.theme().colors();
        let (family, size) = components::live_settings::ui_font(cx);
        div()
            .size_full()
            .font_family(family)
            .text_size(size)
            .bg(colors.background)
            .text_color(colors.text)
            .child(self.onboarding.clone())
    }
}
