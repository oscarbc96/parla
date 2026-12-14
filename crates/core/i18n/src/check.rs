//! Catalog completeness checks, shared by `tests/catalogs.rs` and its fixtures.
//! Behind the `check` feature so the app does not link the Fluent parser.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use fluent_syntax::ast::{
    CallArguments, Entry, Expression, InlineExpression, Pattern, PatternElement, Resource,
};
use regex::Regex;

use crate::LocaleSet;

/// What the checks need to know about one message or term.
#[derive(Default)]
struct Item {
    vars: BTreeSet<String>,
    attrs: BTreeMap<String, BTreeSet<String>>,
}

type Items = BTreeMap<String, Item>;

/// Checks every crate under `<root>/crates`, `<root>/apps` and `<root>/plugins/client` whose `i18n/`
/// folder holds the source catalog (`<source>.ftl` or split `<source>.<component>.ftl` files),
/// with the locales of `<root>/i18n/locales.toml`. Returns one line per problem.
pub fn check_workspace(root: &Path) -> Vec<String> {
    let toml = match std::fs::read_to_string(root.join("i18n/locales.toml")) {
        Ok(t) => t,
        Err(e) => return vec![format!("i18n/locales.toml: {e}")],
    };
    let locales = match LocaleSet::parse(&toml) {
        Ok(l) => l,
        Err(e) => return vec![format!("i18n/locales.toml: {e}")],
    };
    let mut crates = Vec::new();
    let source = locales.source.to_string();
    find_crates(&root.join("crates"), &source, &mut crates);
    find_crates(&root.join("apps"), &source, &mut crates);
    // The client plugins carry their own catalogs; the client never keeps a
    // copy of their text.
    find_crates(&root.join("plugins/client"), &source, &mut crates);
    crates.sort();
    // Crates that look texts up in another crate's catalog (the app's `parla`
    // namespace is read by `settings_window`, `plugins`, ...).
    let foreign = foreign_uses(root);
    let mut errors = Vec::new();
    let mut foreign_errors = BTreeSet::new();
    for dir in crates {
        let rel = dir.strip_prefix(root).unwrap_or(&dir).display().to_string();
        let uses = namespace_of(&dir)
            .and_then(|ns| foreign.get(&ns))
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let (own, others) = check_crate_with(&dir, &locales, uses);
        errors.extend(own.into_iter().map(|e| format!("{rel}/{e}")));
        foreign_errors.extend(others);
    }
    errors.extend(foreign_errors);
    errors
}

/// One use of a catalog id from a crate other than the catalog's own: the file
/// (relative to the workspace root) and the id.
type ForeignUse = (String, String);

/// The namespace a crate declares with `i18n::namespace!("<ns>")`.
fn namespace_of(crate_dir: &Path) -> Option<String> {
    let mut files = Vec::new();
    rs_files(&crate_dir.join("src"), &mut files);
    files.sort();
    files.iter().find_map(|f| {
        let text = std::fs::read_to_string(f).ok()?;
        namespace_in(&text)
    })
}

/// The first `namespace!("<ns>")` call in `text`, ignoring comment lines (doc
/// examples such as `/// i18n::namespace!("<ns>");`).
fn namespace_in(text: &str) -> Option<String> {
    let re = Regex::new(r#"namespace!\(\s*"([^"]+)""#).expect("valid regex");
    let code = text
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    re.captures(&code).map(|c| c[1].to_string())
}

/// Uses of a catalog namespace from other crates, by namespace: calls that name
/// it (`.format("ns", "id"`, `LocalizedText::new("ns", "id"`), and every `t!`
/// of a crate whose local `t!` forwards to it (`.format("ns", $id`).
fn foreign_uses(root: &Path) -> BTreeMap<String, Vec<ForeignUse>> {
    let mut crate_roots = Vec::new();
    for sub in ["crates", "apps", "plugins/client"] {
        find_src_roots(&root.join(sub), &mut crate_roots);
    }
    let named = Regex::new(r#"(?:\.format|LocalizedText::new)\(\s*"([^"]+)"\s*,\s*"([^"]+)""#)
        .expect("valid regex");
    let forward = Regex::new(r#"\.format\(\s*"([^"]+)"\s*,\s*\$id\b"#).expect("valid regex");
    let t_use = Regex::new(r#"\bt!\(\s*[^,()]+,\s*"([^"]+)""#).expect("valid regex");
    let mut out: BTreeMap<String, Vec<ForeignUse>> = BTreeMap::new();
    for src in crate_roots {
        let mut files = Vec::new();
        rs_files(&src, &mut files);
        files.sort();
        let texts: Vec<(String, String)> = files
            .iter()
            .filter_map(|f| {
                let text = std::fs::read_to_string(f).ok()?;
                let code = text
                    .lines()
                    .filter(|l| !l.trim_start().starts_with("//"))
                    .collect::<Vec<_>>()
                    .join("\n");
                let rel = f.strip_prefix(root).unwrap_or(f).display().to_string();
                Some((rel.replace('\\', "/"), code))
            })
            .collect();
        let forwarded: BTreeSet<String> = texts
            .iter()
            .filter(|(_, t)| t.contains("macro_rules! t"))
            .flat_map(|(_, t)| forward.captures_iter(t).map(|c| c[1].to_string()))
            .collect();
        for (rel, text) in &texts {
            for c in named.captures_iter(text) {
                out.entry(c[1].to_string())
                    .or_default()
                    .push((rel.clone(), c[2].to_string()));
            }
            for ns in &forwarded {
                for c in t_use.captures_iter(text) {
                    out.entry(ns.clone())
                        .or_default()
                        .push((rel.clone(), c[1].to_string()));
                }
            }
        }
    }
    out
}

/// Every `<crate>/src` folder under `dir`.
fn find_src_roots(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name();
        if name == "target" || name == "node_modules" || name == "fixtures" {
            continue;
        }
        if name == "src" {
            out.push(path);
        } else {
            find_src_roots(&path, out);
        }
    }
}

fn find_crates(dir: &Path, source: &str, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name();
        if name == "target" || name == "node_modules" || name == "fixtures" {
            continue;
        }
        if name == "i18n" && has_source_catalog(&path, source) {
            if let Some(parent) = path.parent() {
                out.push(parent.to_path_buf());
            }
        } else {
            find_crates(&path, source, out);
        }
    }
}

fn has_source_catalog(i18n_dir: &Path, source: &str) -> bool {
    let Ok(rd) = std::fs::read_dir(i18n_dir) else {
        return false;
    };
    let prefix = format!("{source}.");
    rd.flatten().any(|e| {
        let name = e.file_name().to_string_lossy().into_owned();
        name.starts_with(&prefix) && name.ends_with(".ftl") && e.path().is_file()
    })
}

/// Checks one crate directory holding `i18n/*.ftl` and `src/`. Lines are
/// relative to `crate_dir`.
pub fn check_crate(crate_dir: &Path, locales: &LocaleSet) -> Vec<String> {
    check_crate_with(crate_dir, locales, &[]).0
}

/// Like [`check_crate`], with the uses of this catalog from other crates. Returns the crate's own
/// problems (relative to `crate_dir`) and the problems in the other crates' files (relative to
/// the workspace root).
fn check_crate_with(
    crate_dir: &Path,
    locales: &LocaleSet,
    foreign: &[ForeignUse],
) -> (Vec<String>, Vec<String>) {
    let mut foreign_errors = Vec::new();
    let mut errors = Vec::new();
    let i18n_dir = crate_dir.join("i18n");
    let source = locales.source.to_string();
    let codes: BTreeSet<String> = locales.locales.iter().map(|l| l.code.to_string()).collect();

    // 1. Files match the locale list. A locale owns `en.ftl` or every
    // `en.<component>.ftl` in the folder.
    let mut by_code: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    if let Ok(rd) = std::fs::read_dir(&i18n_dir) {
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(stem) = name.strip_suffix(".ftl") else {
                continue;
            };
            let code = stem.split('.').next().unwrap_or(stem).to_string();
            if !codes.contains(&code) {
                errors.push(format!("i18n/{name}: locale is not listed in locales.toml"));
                continue;
            }
            by_code.entry(code).or_default().push(entry.path());
        }
    }
    for files in by_code.values_mut() {
        files.sort();
    }

    let Some(en_files) = by_code.get(&source) else {
        errors.push(format!("i18n/{source}.ftl: file is missing"));
        return (errors, foreign_errors);
    };
    let en_text = read_files(en_files);
    let en = parse_files(&i18n_dir, en_files, &mut errors);

    for code in codes.iter().filter(|c| **c != source) {
        let file = format!("i18n/{code}.ftl");
        let Some(files) = by_code.get(code) else {
            errors.push(format!("{file}: file is missing"));
            continue;
        };
        if let (Some(tr), Some(en)) = (parse_files(&i18n_dir, files, &mut errors), &en) {
            compare(&file, en, &tr, &mut errors);
        }
    }

    // 5. `t!` ids exist in en.ftl; en.ftl ids are used.
    if let Some(en) = &en {
        let mut used = scan_t_ids(&crate_dir.join("src"), crate_dir, &mut errors, en);
        for (file, id) in foreign {
            if en.contains_key(id) {
                used.insert(id.clone());
            } else {
                foreign_errors.push(format!("{file}: t! id \"{id}\" is not in {source}.ftl"));
            }
        }
        let ok = unused_ok(&en_text);
        for id in en.keys().filter(|id| !id.starts_with('-')) {
            if !used.contains(id) && !ok.contains(id) {
                errors.push(format!(
                    "i18n/{source}.ftl: message \"{id}\" is never used (add it to `# unused-ok:` if intended)"
                ));
            }
        }
    }
    (errors, foreign_errors)
}

fn read_files(files: &[PathBuf]) -> String {
    files
        .iter()
        .filter_map(|p| std::fs::read_to_string(p).ok())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Parses every file of one locale and merges their messages. A duplicate id
/// keeps the first file's message, so a split cannot silently shadow one.
fn parse_files(dir: &Path, files: &[PathBuf], errors: &mut Vec<String>) -> Option<Items> {
    let mut all = Items::new();
    let mut valid = true;
    for path in files {
        let name = path.strip_prefix(dir).unwrap_or(path).display().to_string();
        let file = format!("i18n/{name}");
        let Ok(text) = std::fs::read_to_string(path) else {
            errors.push(format!("{file}: file is missing"));
            valid = false;
            continue;
        };
        match parse(&file, &text, errors) {
            Some(items) => {
                for (id, item) in items {
                    all.entry(id).or_insert(item);
                }
            }
            None => valid = false,
        }
    }
    valid.then_some(all)
}

fn parse(file: &str, text: &str, errors: &mut Vec<String>) -> Option<Items> {
    let res = match fluent_syntax::parser::parse(text) {
        Ok(r) => r,
        Err((_, errs)) => {
            for e in errs {
                let line = text[..e.pos.start.min(text.len())].matches('\n').count() + 1;
                errors.push(format!("{file}: parse error at line {line}: {}", e.kind));
            }
            return None;
        }
    };
    Some(collect(&res))
}

fn collect(res: &Resource<&str>) -> Items {
    let mut items = Items::new();
    for entry in &res.body {
        let (id, value, attributes) = match entry {
            Entry::Message(m) => (m.id.name.to_string(), &m.value, &m.attributes),
            Entry::Term(t) => (
                format!("-{}", t.id.name),
                &Some(t.value.clone()),
                &t.attributes,
            ),
            _ => continue,
        };
        let mut item = Item::default();
        if let Some(p) = value {
            pattern_vars(p, &mut item.vars);
        }
        for a in attributes {
            let mut vars = BTreeSet::new();
            pattern_vars(&a.value, &mut vars);
            item.attrs.insert(a.id.name.to_string(), vars);
        }
        items.insert(id, item);
    }
    items
}

fn pattern_vars(p: &Pattern<&str>, out: &mut BTreeSet<String>) {
    for el in &p.elements {
        if let PatternElement::Placeable { expression } = el {
            expr_vars(expression, out);
        }
    }
}

fn expr_vars(e: &Expression<&str>, out: &mut BTreeSet<String>) {
    match e {
        Expression::Inline(i) => inline_vars(i, out),
        Expression::Select { selector, variants } => {
            inline_vars(selector, out);
            for v in variants {
                pattern_vars(&v.value, out);
            }
        }
    }
}

fn inline_vars(i: &InlineExpression<&str>, out: &mut BTreeSet<String>) {
    match i {
        InlineExpression::VariableReference { id } => {
            out.insert(id.name.to_string());
        }
        InlineExpression::Placeable { expression } => expr_vars(expression, out),
        InlineExpression::FunctionReference { arguments, .. } => call_vars(arguments, out),
        InlineExpression::TermReference {
            arguments: Some(arguments),
            ..
        } => call_vars(arguments, out),
        _ => {}
    }
}

fn call_vars(a: &CallArguments<&str>, out: &mut BTreeSet<String>) {
    for p in &a.positional {
        inline_vars(p, out);
    }
    for n in &a.named {
        inline_vars(&n.value, out);
    }
}

/// 3 and 4: same ids and attributes as the source; no invented variables.
fn compare(file: &str, en: &Items, tr: &Items, errors: &mut Vec<String>) {
    for id in en.keys().filter(|id| !tr.contains_key(*id)) {
        errors.push(format!("{file}: missing {} \"{id}\"", kind(id)));
    }
    for (id, t) in tr {
        let Some(s) = en.get(id) else {
            errors.push(format!("{file}: {} \"{id}\" is not in en.ftl", kind(id)));
            continue;
        };
        for a in s.attrs.keys().filter(|a| !t.attrs.contains_key(*a)) {
            errors.push(format!(
                "{file}: {} \"{id}\" is missing attribute \".{a}\"",
                kind(id)
            ));
        }
        for a in t.attrs.keys().filter(|a| !s.attrs.contains_key(*a)) {
            errors.push(format!(
                "{file}: {} \"{id}\" has attribute \".{a}\" not in en.ftl",
                kind(id)
            ));
        }
        let mut allowed = s.vars.clone();
        for v in s.attrs.values() {
            allowed.extend(v.iter().cloned());
        }
        let mut used = t.vars.clone();
        for v in t.attrs.values() {
            used.extend(v.iter().cloned());
        }
        for v in used.difference(&allowed) {
            errors.push(format!(
                "{file}: {} \"{id}\" uses unknown variable \"${v}\"",
                kind(id)
            ));
        }
    }
}

fn kind(id: &str) -> &'static str {
    if id.starts_with('-') {
        "term"
    } else {
        "message"
    }
}

fn unused_ok(en_text: &str) -> BTreeSet<String> {
    en_text
        .lines()
        .filter_map(|l| l.trim_start_matches('#').trim().strip_prefix("unused-ok:"))
        .flat_map(|rest| rest.split_whitespace().map(str::to_string))
        .collect()
}

/// Literal ids passed to `t!` under `src`; reports ids missing from `en`.
fn scan_t_ids(
    src: &Path,
    crate_dir: &Path,
    errors: &mut Vec<String>,
    en: &Items,
) -> BTreeSet<String> {
    let re = Regex::new(r#"\bt!\(\s*[^,()]+,\s*"([^"]+)""#).expect("valid regex");
    // A deferred text names its catalog and id (`LocalizedText::new("web", "id")`):
    // it counts as a use of that id here, and is never an error (the namespace
    // may be another crate's).
    let deferred =
        Regex::new(r#"\bLocalizedText::new\(\s*"[^"]+"\s*,\s*"([^"]+)""#).expect("valid regex");
    let mut files = Vec::new();
    rs_files(src, &mut files);
    files.sort();
    let mut used = BTreeSet::new();
    for f in files {
        let Ok(text) = std::fs::read_to_string(&f) else {
            continue;
        };
        // Doc and line comments show example ids; only code counts.
        let text: String = text
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        let rel = f
            .strip_prefix(crate_dir)
            .unwrap_or(&f)
            .display()
            .to_string()
            // One spelling on every OS: `src/lib.rs`, not `src\lib.rs`.
            .replace('\\', "/");
        for cap in re.captures_iter(&text) {
            let id = cap[1].to_string();
            if !en.contains_key(&id) {
                errors.push(format!("{rel}: t! id \"{id}\" is not in en.ftl"));
            }
            used.insert(id);
        }
        for cap in deferred.captures_iter(&text) {
            if en.contains_key(&cap[1]) {
                used.insert(cap[1].to_string());
            }
        }
    }
    used
}

fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            rs_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::namespace_in;

    #[test]
    fn namespace_skips_comment_examples() {
        let text =
            "/// i18n::namespace!(\"<ns>\");\n// namespace!(\"other\")\nnamespace!(\"x\");\n";
        assert_eq!(namespace_in(text).as_deref(), Some("x"));
    }
}
