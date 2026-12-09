//! The scope table against the router: every `.route(..)` the server
//! registers has a row, a dash cell is a method the router lacks, and a public
//! cell is a handler without a token. It reads the sources of this crate, so
//! it lives here and not with the table in `server_base`.

use parla_server::auth::scopes::{TABLE, row_for};

fn segments(path: &str) -> Vec<&str> {
    let rest = path.find("/v1/").map_or(path, |i| &path[i + 1..]);
    rest.split('/').filter(|s| !s.is_empty()).collect()
}

fn is_param(s: &str) -> bool {
    s.starts_with('{') && s.ends_with('}')
}

/// One `.route(..)` of the router sources.
struct Route {
    path: String,
    /// Method and the name of its handler.
    methods: Vec<(&'static str, String)>,
    file: std::path::PathBuf,
}

fn rs_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            rs_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// Every route the server registers, read from the `.route(..)` calls of
/// its sources (the router cannot be listed once it is built).
fn router_routes() -> Vec<Route> {
    let root =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/server/http/src");
    let mut files = vec![];
    rs_files(&root, &mut files);
    files.sort();
    let mut out = vec![];
    for f in files {
        let text = std::fs::read_to_string(&f).unwrap();
        let mut at = 0;
        while let Some(p) = text[at..].find(".route(") {
            let start = at + p + ".route(".len();
            at = start;
            let b = text.as_bytes();
            let (mut depth, mut j, mut quoted) = (1, start, false);
            while j < b.len() && depth > 0 {
                match b[j] {
                    b'"' => quoted = !quoted,
                    b'(' if !quoted => depth += 1,
                    b')' if !quoted => depth -= 1,
                    _ => {}
                }
                j += 1;
            }
            let body = &text[start..j - 1];
            let q1 = body.find('"').expect("a route starts with its path");
            let q2 = q1 + 1 + body[q1 + 1..].find('"').unwrap();
            let path = body[q1 + 1..q2].to_owned();
            // The one route built from the operator's path prefix: the
            // same public handler as the plain well-known document.
            if path.ends_with("{prefix}") {
                continue;
            }
            let rest = &body[q2 + 1..];
            let mut methods = vec![];
            for m in ["get", "post", "put", "patch", "delete"] {
                let mut k = 0;
                while let Some(x) = rest[k..].find(&format!("{m}(")) {
                    let pos = k + x;
                    k = pos + m.len() + 1;
                    let prev = rest[..pos].chars().next_back();
                    if prev.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                        continue;
                    }
                    let handler: String = rest[k..]
                        .chars()
                        .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == ':')
                        .collect();
                    methods.push((m, handler));
                }
            }
            assert!(!methods.is_empty(), "no method found in route {path}");
            out.push(Route {
                path,
                methods,
                file: f.clone(),
            });
        }
    }
    out
}

/// `/v1/workspaces/{w}/bots` and `w/bots` both give `v1/workspaces/{}/bots`.
fn shape_of_path(path: &str) -> String {
    segments(path)
        .iter()
        .map(|s| if is_param(s) { "{}" } else { s })
        .collect::<Vec<_>>()
        .join("/")
}

fn shape_of_pattern(pattern: &str) -> String {
    let full = match pattern.strip_prefix("w/") {
        Some(rest) => format!("v1/workspaces/{{w}}/{rest}"),
        None => pattern.to_owned(),
    };
    full.split('/')
        .map(|s| if is_param(s) { "{}" } else { s })
        .collect::<Vec<_>>()
        .join("/")
}

#[test]
fn every_router_route_is_in_the_table() {
    let routes = router_routes();
    assert!(routes.len() > 250, "{} routes found", routes.len());
    let mut bad = vec![];
    for r in &routes {
        let Some((pattern, rd, wr)) = row_for(&r.path) else {
            bad.push(format!("{}: no row", r.path));
            continue;
        };
        if shape_of_pattern(pattern) != shape_of_path(&r.path) {
            bad.push(format!("{}: best fit is `{pattern}`", r.path));
        }
        for (m, _) in &r.methods {
            let cell = if *m == "get" { rd } else { wr };
            if cell == "-" {
                bad.push(format!("{} {m}: the table says no such method", r.path));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn a_dash_cell_is_a_method_the_router_lacks_and_no_row_is_stale() {
    let routes = router_routes();
    let mut bad = vec![];
    for (pattern, rd, wr) in TABLE {
        let shape = shape_of_pattern(pattern);
        let Some(r) = routes.iter().find(|r| shape_of_path(&r.path) == shape) else {
            bad.push(format!("{pattern}: no such route"));
            continue;
        };
        let gets = r.methods.iter().any(|(m, _)| *m == "get");
        let others = r.methods.iter().any(|(m, _)| *m != "get");
        if gets == (*rd == "-") {
            bad.push(format!(
                "{pattern}: GET cell `{rd}` but router get = {gets}"
            ));
        }
        if others == (*wr == "-") {
            bad.push(format!(
                "{pattern}: write cell `{wr}` but router writes = {others}"
            ));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// A route with no token check has handlers that never take `Authed`.
#[test]
fn a_public_cell_is_a_handler_without_a_token() {
    let mut bad = vec![];
    for r in router_routes() {
        let (_, rd, wr) = row_for(&r.path).unwrap();
        for (m, h) in &r.methods {
            let cell = if *m == "get" { rd } else { wr };
            if cell != "public" {
                continue;
            }
            let name = h.rsplit("::").next().unwrap();
            let text = std::fs::read_to_string(&r.file).unwrap();
            let Some(at) = text
                .find(&format!("fn {name}("))
                .or_else(|| text.find(&format!("fn {name}<")))
            else {
                continue;
            };
            let sig = &text[at..];
            let sig = &sig[..sig.find("{\n").unwrap_or(sig.len())];
            if sig.contains("Authed") {
                bad.push(format!("{} {m}: `{name}` takes Authed", r.path));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
