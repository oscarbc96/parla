//! `parla-server`: serves one organisation from a data directory. See
//! `parla-server --help` and `server/docs/operations.md`.

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    // The extraction child starts no runtime and no threads: its address-space
    // limit must only have to hold the parser's own memory.
    if args.get(1).map(String::as_str) == Some(parla_server::extract::isolate::CHILD_CMD) {
        return parla_server::extract::isolate::child_main(&args[2..]);
    }
    match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt.block_on(parla_server::cli::main_with(args)),
        Err(e) => {
            eprintln!("parla-server: cannot start the runtime: {e}");
            ExitCode::from(1)
        }
    }
}
