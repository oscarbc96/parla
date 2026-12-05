//! Engine test guest: `activate(install)` calls `exit(3)` through
//! `wasi:cli/exit`; any other reason returns at once.

wit_bindgen::generate!({ world: "parla:client-plugin/plugin", path: "../../../../../crates/plugins/parla_client_plugin_api/wit" });

use exports::parla::client_plugin::lifecycle::{ActivateReason, Guest};
use parla::client_plugin::types::Error;

struct Exit;

impl Guest for Exit {
    fn activate(reason: ActivateReason) -> Result<(), Error> {
        if reason == ActivateReason::Install {
            std::process::exit(3);
        }
        Ok(())
    }
}

export!(Exit);
