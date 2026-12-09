//! `parla-conformance`: runs the protocol conformance suite against a server.

use std::process::ExitCode;
use std::time::Duration;

use server_conformance::{Settings, registry, run};

const HELP: &str = "parla-conformance: black-box conformance suite for the Parla protocol

USAGE
  parla-conformance --url <address> --token <t1> --token <t2> [--token <t3>] [options]

OPTIONS
  --url <address>        Server address (discovery is {address}/.well-known/parla)
  --token <token>        Bearer token of a test user; give two or three, all in one workspace.
                         The first user should be an owner or admin, or admin checks are skipped.
  --only <ids>           Comma separated check ids or prefixes (P10, P10.3-resume-after)
  --skip <ids>           Comma separated check ids or prefixes to leave out
  --list                 Print the checks and exit
  --json <file|->        Write the machine-readable report ('-' for stdout)
  --exhaust-rate-limit   Also run the check that exhausts a rate limit
  --strict               Exit non-zero on a SHOULD failure too
  --timeout <seconds>    Per-check time limit (default 60)

Exit status: 0 when no MUST check failed, 1 otherwise, 2 for a setup error.";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut url = None;
    let mut tokens = vec![];
    let mut s = Settings::new("", vec![]);
    let mut list = false;
    let mut strict = false;
    let mut json: Option<String> = None;
    let mut i = 0;
    let next = |i: &mut usize| -> Option<String> {
        *i += 1;
        args.get(*i).cloned()
    };
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                println!("{HELP}");
                return ExitCode::SUCCESS;
            }
            "--url" => url = next(&mut i),
            "--token" => tokens.extend(next(&mut i)),
            "--only" => s.select.only.extend(
                next(&mut i)
                    .unwrap_or_default()
                    .split(',')
                    .map(str::to_owned),
            ),
            "--skip" => s.select.skip.extend(
                next(&mut i)
                    .unwrap_or_default()
                    .split(',')
                    .map(str::to_owned),
            ),
            "--json" => json = next(&mut i),
            "--list" => list = true,
            "--strict" => strict = true,
            "--exhaust-rate-limit" => s.exhaust_rate_limit = true,
            "--timeout" => {
                let n = next(&mut i)
                    .and_then(|n| n.parse::<u64>().ok())
                    .unwrap_or(60);
                s.timeout = Duration::from_secs(n);
            }
            other => {
                eprintln!("unknown argument `{other}`\n\n{HELP}");
                return ExitCode::from(2);
            }
        }
        i += 1;
    }
    if list {
        for c in registry() {
            if s.select.wants(c.id) {
                println!(
                    "{:<44} {:<6} {:<22} {}",
                    c.id,
                    c.level.as_str(),
                    c.cap.map(|c| format!("[{c}]")).unwrap_or_default(),
                    c.title
                );
            }
        }
        return ExitCode::SUCCESS;
    }
    let Some(url) = url else {
        eprintln!("--url is required\n\n{HELP}");
        return ExitCode::from(2);
    };
    if tokens.len() < 2 {
        eprintln!("give at least two --token values\n\n{HELP}");
        return ExitCode::from(2);
    }
    s.url = url;
    s.tokens = tokens;
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("runtime: {e}");
            return ExitCode::from(2);
        }
    };
    let report = match rt.block_on(run(&s)) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("setup failed: {e}");
            return ExitCode::from(2);
        }
    };
    print!("{}", report.table());
    if let Some(p) = json {
        let text = serde_json::to_string_pretty(&report.json()).unwrap_or_default();
        if p == "-" {
            println!("{text}");
        } else if let Err(e) = std::fs::write(&p, text) {
            eprintln!("cannot write {p}: {e}");
            return ExitCode::from(2);
        }
    }
    if report.must_failures() > 0 || (strict && report.should_failures() > 0) {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}
