//! The `parla mcp` shim as its own binary, so `crates/desktop/mcp/tests/shim.rs` can run
//! it without the app (the `parla` binary is covered by `apps/desktop/tests/cli.rs`).

fn main() -> std::process::ExitCode {
    mcp::shim::main()
}
