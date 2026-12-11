//! Rust guest SDK for Parla plugins.
//!
//! A plugin implements [`Plugin`] and calls [`export!`] with the extension
//! points its manifest declares:
//!
//! ```ignore
//! use parla_client_plugin_sdk::{Error, Plugin, export, types::Context};
//!
//! struct Hello;
//! impl Plugin for Hello {
//!     fn run_command(_id: String, _cx: Context) -> Result<(), Error> {
//!         parla_client_plugin_sdk::host::ui::toast("Hello", parla_client_plugin_sdk::host::ui::ToastKind::Info)
//!     }
//! }
//! export!(Hello with [commands]);
//! ```
//!
//! The component then exports `lifecycle` plus exactly the listed
//! interfaces, so it matches its manifest.

#[cfg(all(not(target_arch = "wasm32"), not(feature = "testing")))]
compile_error!(
    "parla_client_plugin_sdk builds natively only for tests: build the plugin with \
     `cargo build --target wasm32-wasip2`, or test it with the SDK's `testing` \
     feature (a dev-dependency with `features = [\"testing\"]`)."
);

pub mod export;
pub mod host;
mod state;
#[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
pub mod testing;
pub mod view;

pub use bindings::exports::parla::client_plugin::lifecycle::ActivateReason;
pub use bindings::parla::client_plugin::types;
pub use export::Plugin;
pub use state::State;
pub use types::Error;

/// `composer-transforms` types: [`transforms::TransformResult`].
pub use ext::composer_transforms::exports::parla::client_plugin::composer_transforms as transforms;
/// `event-hooks` types: [`hooks::Event`] and its records.
pub use ext::event_hooks::exports::parla::client_plugin::event_hooks as hooks;
/// `media-provider` types: [`media::MediaItem`] and [`media::MediaPage`].
pub use ext::media_provider::exports::parla::client_plugin::media_provider as media;
/// `notification-filter` types: [`notifications::Notification`] and
/// [`notifications::Decision`].
pub use ext::notification_filter::exports::parla::client_plugin::notification_filter as notifications;
/// `renderer` types: [`renderer::Rendered`].
pub use ext::renderer::exports::parla::client_plugin::renderer;
/// `slash-commands` types: [`slash::SlashResult`].
pub use ext::slash_commands::exports::parla::client_plugin::slash_commands as slash;

#[doc(hidden)]
pub mod bindings {
    //! Bindings for the base world `parla:client-plugin/plugin`: every host import,
    //! the shared types and the `lifecycle` export. With `pub_export_macro`
    //! wit-bindgen describes the exports only inside the export macro, so a
    //! plugin's component exports what its `export!` call lists.
    wit_bindgen::generate!({
        world: "parla:client-plugin/plugin",
        path: "../../../crates/plugins/parla_client_plugin_api/wit",
        pub_export_macro: true,
        default_bindings_module: "parla_client_plugin_sdk::bindings",
        export_macro_name: "export_base",
        generate_unused_types: true,
        additional_derives: [PartialEq],
    });
}

#[doc(hidden)]
pub mod ext {
    //! One module per optional extension point, each generated from a world
    //! that exports only that interface. `export!` invokes the export macro
    //! of each listed module, so wit-component merges exactly those worlds
    //! into the component. Shared types come from [`crate::bindings`].

    pub mod deactivation {
        wit_bindgen::generate!({
            path: "../../../crates/plugins/parla_client_plugin_api/wit",
            inline: "package parla:sdk; world ext-deactivation { export parla:client-plugin/deactivation@0.2.0; }",
            world: "parla:sdk/ext-deactivation",
            pub_export_macro: true,
            additional_derives: [PartialEq],
            default_bindings_module: "parla_client_plugin_sdk::ext::deactivation",
            with: {
                "parla:client-plugin/types@0.2.0": crate::bindings::parla::client_plugin::types,
            },
        });
    }

    pub mod migration {
        wit_bindgen::generate!({
            path: "../../../crates/plugins/parla_client_plugin_api/wit",
            inline: "package parla:sdk; world ext-migration { export parla:client-plugin/migration@0.2.0; }",
            world: "parla:sdk/ext-migration",
            pub_export_macro: true,
            additional_derives: [PartialEq],
            default_bindings_module: "parla_client_plugin_sdk::ext::migration",
            with: {
                "parla:client-plugin/types@0.2.0": crate::bindings::parla::client_plugin::types,
            },
        });
    }

    pub mod commands {
        wit_bindgen::generate!({
            path: "../../../crates/plugins/parla_client_plugin_api/wit",
            inline: "package parla:sdk; world ext-commands { export parla:client-plugin/commands@0.2.0; }",
            world: "parla:sdk/ext-commands",
            pub_export_macro: true,
            additional_derives: [PartialEq],
            default_bindings_module: "parla_client_plugin_sdk::ext::commands",
            with: {
                "parla:client-plugin/types@0.2.0": crate::bindings::parla::client_plugin::types,
            },
        });
    }

    pub mod slash_commands {
        wit_bindgen::generate!({
            path: "../../../crates/plugins/parla_client_plugin_api/wit",
            inline: "package parla:sdk; world ext-slash-commands { export parla:client-plugin/slash-commands@0.2.0; }",
            world: "parla:sdk/ext-slash-commands",
            pub_export_macro: true,
            additional_derives: [PartialEq],
            default_bindings_module: "parla_client_plugin_sdk::ext::slash_commands",
            with: {
                "parla:client-plugin/types@0.2.0": crate::bindings::parla::client_plugin::types,
                "parla:client-plugin/view@0.2.0": crate::bindings::parla::client_plugin::view,
            },
        });
    }

    pub mod message_actions {
        wit_bindgen::generate!({
            path: "../../../crates/plugins/parla_client_plugin_api/wit",
            inline: "package parla:sdk; world ext-message-actions { export parla:client-plugin/message-actions@0.2.0; }",
            world: "parla:sdk/ext-message-actions",
            pub_export_macro: true,
            additional_derives: [PartialEq],
            default_bindings_module: "parla_client_plugin_sdk::ext::message_actions",
            with: {
                "parla:client-plugin/types@0.2.0": crate::bindings::parla::client_plugin::types,
            },
        });
    }

    pub mod event_hooks {
        wit_bindgen::generate!({
            path: "../../../crates/plugins/parla_client_plugin_api/wit",
            inline: "package parla:sdk; world ext-event-hooks { export parla:client-plugin/event-hooks@0.2.0; }",
            world: "parla:sdk/ext-event-hooks",
            pub_export_macro: true,
            additional_derives: [PartialEq],
            default_bindings_module: "parla_client_plugin_sdk::ext::event_hooks",
            with: {
                "parla:client-plugin/types@0.2.0": crate::bindings::parla::client_plugin::types,
            },
        });
    }

    pub mod notification_filter {
        wit_bindgen::generate!({
            path: "../../../crates/plugins/parla_client_plugin_api/wit",
            inline: "package parla:sdk; world ext-notification-filter { export parla:client-plugin/notification-filter@0.2.0; }",
            world: "parla:sdk/ext-notification-filter",
            pub_export_macro: true,
            additional_derives: [PartialEq],
            default_bindings_module: "parla_client_plugin_sdk::ext::notification_filter",
            with: {
                "parla:client-plugin/types@0.2.0": crate::bindings::parla::client_plugin::types,
            },
        });
    }

    pub mod composer_transforms {
        wit_bindgen::generate!({
            path: "../../../crates/plugins/parla_client_plugin_api/wit",
            inline: "package parla:sdk; world ext-composer-transforms { export parla:client-plugin/composer-transforms@0.2.0; }",
            world: "parla:sdk/ext-composer-transforms",
            pub_export_macro: true,
            additional_derives: [PartialEq],
            default_bindings_module: "parla_client_plugin_sdk::ext::composer_transforms",
            with: {
                "parla:client-plugin/types@0.2.0": crate::bindings::parla::client_plugin::types,
            },
        });
    }

    pub mod renderer {
        wit_bindgen::generate!({
            path: "../../../crates/plugins/parla_client_plugin_api/wit",
            inline: "package parla:sdk; world ext-renderer { export parla:client-plugin/renderer@0.2.0; }",
            world: "parla:sdk/ext-renderer",
            pub_export_macro: true,
            additional_derives: [PartialEq],
            default_bindings_module: "parla_client_plugin_sdk::ext::renderer",
            with: {
                "parla:client-plugin/types@0.2.0": crate::bindings::parla::client_plugin::types,
                "parla:client-plugin/view@0.2.0": crate::bindings::parla::client_plugin::view,
            },
        });
    }

    pub mod views {
        wit_bindgen::generate!({
            path: "../../../crates/plugins/parla_client_plugin_api/wit",
            inline: "package parla:sdk; world ext-views { export parla:client-plugin/views@0.2.0; }",
            world: "parla:sdk/ext-views",
            pub_export_macro: true,
            additional_derives: [PartialEq],
            default_bindings_module: "parla_client_plugin_sdk::ext::views",
            with: {
                "parla:client-plugin/types@0.2.0": crate::bindings::parla::client_plugin::types,
                "parla:client-plugin/view@0.2.0": crate::bindings::parla::client_plugin::view,
            },
        });
    }

    pub mod settings_listener {
        wit_bindgen::generate!({
            path: "../../../crates/plugins/parla_client_plugin_api/wit",
            inline: "package parla:sdk; world ext-settings-listener { export parla:client-plugin/settings-listener@0.2.0; }",
            world: "parla:sdk/ext-settings-listener",
            pub_export_macro: true,
            additional_derives: [PartialEq],
            default_bindings_module: "parla_client_plugin_sdk::ext::settings_listener",
            with: {
                "parla:client-plugin/types@0.2.0": crate::bindings::parla::client_plugin::types,
            },
        });
    }

    pub mod mcp_tools {
        wit_bindgen::generate!({
            path: "../../../crates/plugins/parla_client_plugin_api/wit",
            inline: "package parla:sdk; world ext-mcp-tools { export parla:client-plugin/mcp-tools@0.2.0; }",
            world: "parla:sdk/ext-mcp-tools",
            pub_export_macro: true,
            additional_derives: [PartialEq],
            default_bindings_module: "parla_client_plugin_sdk::ext::mcp_tools",
            with: {
                "parla:client-plugin/types@0.2.0": crate::bindings::parla::client_plugin::types,
            },
        });
    }

    pub mod media_provider {
        wit_bindgen::generate!({
            path: "../../../crates/plugins/parla_client_plugin_api/wit",
            inline: "package parla:sdk; world ext-media-provider { export parla:client-plugin/media-provider@0.2.0; }",
            world: "parla:sdk/ext-media-provider",
            pub_export_macro: true,
            additional_derives: [PartialEq],
            default_bindings_module: "parla_client_plugin_sdk::ext::media_provider",
            with: {
                "parla:client-plugin/types@0.2.0": crate::bindings::parla::client_plugin::types,
            },
        });
    }
}
