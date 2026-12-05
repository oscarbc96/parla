//! Workflow definitions: validation, templates and the field rules shared by
//! workflow forms and bot modals (protocol 9.11, 9.12). Pure functions.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

pub const SCHEMA_VERSION: u64 = 1;
pub const MAX_STEPS: usize = 20;
/// Steps in one arm of an `if`.
pub const MAX_ARM_STEPS: usize = 10;
/// Nesting of `if` inside `if`.
pub const MAX_IF_DEPTH: usize = 3;
/// Steps in all, arms included.
pub const MAX_TOTAL_STEPS: usize = 50;
pub const MAX_DEF_BYTES: usize = 64 * 1024;
/// Characters of any variable value.
pub const MAX_VALUE_CHARS: usize = 2000;
pub const MAX_FIELDS: usize = 50;
pub const MAX_OPTIONS: usize = 25;
pub const RECURRENCES: &[&str] = &["daily", "weekly", "monthly", "yearly", "weekdays"];
const FIELD_TYPES: &[&str] = &[
    "short_text",
    "long_text",
    "select",
    "multi_select",
    "person",
    "date",
    "checkbox",
    "time",
    "conversation",
    "multi_person",
    "multi_conversation",
    "radio_buttons",
    "checkboxes",
    "number",
    "email",
    "url",
    "file",
    "rich_text",
];

type Res<T> = Result<T, String>;

fn err<T>(path: &str, m: &str) -> Res<T> {
    Err(format!("{path}: {m}"))
}

/// A name of `a-z`, `0-9` and `_`, 1 to 40 characters.
pub fn valid_name(n: &str) -> bool {
    (1..=40).contains(&n.len())
        && n.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn obj<'a>(v: &'a Value, path: &str) -> Res<&'a Map<String, Value>> {
    v.as_object()
        .ok_or_else(|| format!("{path}: must be an object"))
}

fn only(o: &Map<String, Value>, allowed: &[&str], path: &str) -> Res<()> {
    match o.keys().find(|k| !allowed.contains(&k.as_str())) {
        Some(k) => err(path, &format!("unknown field `{k}`")),
        None => Ok(()),
    }
}

fn text(o: &Map<String, Value>, key: &str, min: usize, max: usize, path: &str) -> Res<String> {
    let p = format!("{path}.{key}");
    let s = o
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{p}: required text"))?;
    let n = s.chars().count();
    if n < min || n > max || s.chars().any(|c| c.is_control() && c != '\n') {
        return err(&p, &format!("{min} to {max} characters"));
    }
    Ok(s.to_owned())
}

fn opt_text(o: &Map<String, Value>, key: &str, max: usize, path: &str) -> Res<()> {
    if o.get(key).is_some_and(|v| !v.is_null()) {
        text(o, key, 0, max, path)?;
    }
    Ok(())
}

/// Validates the fields of a form (`fields` is the array).
pub fn validate_fields(fields: &Value, path: &str) -> Res<()> {
    let list = fields
        .as_array()
        .ok_or_else(|| format!("{path}: must be a list"))?;
    if list.is_empty() || list.len() > MAX_FIELDS {
        return err(path, &format!("1 to {MAX_FIELDS} fields"));
    }
    let mut seen = vec![];
    for (i, f) in list.iter().enumerate() {
        let p = format!("{path}[{i}]");
        let o = obj(f, &p)?;
        only(
            o,
            &[
                "name",
                "label",
                "type",
                "required",
                "options",
                "placeholder",
                "initial",
                "max_selected",
                "min",
                "max",
                "decimal",
            ],
            &p,
        )?;
        let name = text(o, "name", 1, 40, &p)?;
        if !valid_name(&name) {
            return err(&p, "name is a-z, 0-9 and _");
        }
        if seen.contains(&name) {
            return err(&p, "duplicate name");
        }
        seen.push(name);
        text(o, "label", 1, 75, &p)?;
        opt_text(o, "placeholder", 75, &p)?;
        if o.get("required").is_some_and(|v| !v.is_boolean()) {
            return err(&p, "required is true or false");
        }
        let ty = text(o, "type", 1, 20, &p)?;
        if ty == "overflow" {
            return err(
                &p,
                "overflow menus are for messages, not for modals or forms",
            );
        }
        if !FIELD_TYPES.contains(&ty.as_str()) {
            return err(&p, "unknown field type");
        }
        if ty != "number" && ["min", "max", "decimal"].iter().any(|k| o.contains_key(*k)) {
            return err(&p, "min, max and decimal are only for number fields");
        }
        if ty == "number" {
            check_number_bounds(o, &p)?;
        }
        if matches!(ty.as_str(), "radio_buttons" | "checkboxes") {
            let offered = super::elements::validate_options(o, 1, 10, &p)?;
            check_initial(&ty, o, &offered, &p)?;
            continue;
        }
        if o.contains_key("max_selected")
            && !matches!(
                ty.as_str(),
                "multi_select" | "multi_person" | "multi_conversation"
            )
        {
            return err(&p, "max_selected is only for multiple-choice fields");
        }
        if let Some(m) = o.get("max_selected")
            && !m.as_u64().is_some_and(|n| (1..=100).contains(&n))
        {
            return err(&p, "max_selected is 1 to 100");
        }
        let choice = matches!(ty.as_str(), "select" | "multi_select");
        let mut offered: Vec<String> = vec![];
        match (choice, o.get("options")) {
            (true, Some(opts)) => {
                let arr = opts
                    .as_array()
                    .filter(|a| (1..=MAX_OPTIONS).contains(&a.len()))
                    .ok_or_else(|| format!("{p}.options: 1 to {MAX_OPTIONS} options"))?;
                for (j, opt) in arr.iter().enumerate() {
                    let q = format!("{p}.options[{j}]");
                    let oo = obj(opt, &q)?;
                    only(oo, &["value", "label"], &q)?;
                    offered.push(text(oo, "value", 1, 100, &q)?);
                    text(oo, "label", 1, 75, &q)?;
                }
            }
            (true, None) => return err(&p, "options are required"),
            (false, Some(_)) => return err(&p, "options are only for select fields"),
            (false, None) => {}
        }
        check_initial(&ty, o, &offered, &p)?;
    }
    Ok(())
}

/// `min` and `max` of a number field are numbers with `min` not above `max`;
/// `decimal` is true or false.
fn check_number_bounds(o: &Map<String, Value>, p: &str) -> Res<()> {
    let num = |k: &str| -> Res<Option<f64>> {
        match o.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Number(n)) => Ok(n.as_f64().filter(|f| f.is_finite())),
            Some(_) => err(p, &format!("{k} is a number")),
        }
    };
    if let (Some(lo), Some(hi)) = (num("min")?, num("max")?)
        && lo > hi
    {
        return err(p, "min is not above max");
    }
    if o.get("decimal")
        .is_some_and(|v| !v.is_null() && !v.is_boolean())
    {
        return err(p, "decimal is true or false");
    }
    Ok(())
}

/// Whether `n` fits a number field.
fn number_ok(n: &serde_json::Number, f: &Value) -> bool {
    let Some(x) = n.as_f64().filter(|x| x.is_finite()) else {
        return false;
    };
    if !f["decimal"].as_bool().unwrap_or(false) && x.fract() != 0.0 {
        return false;
    }
    f["min"].as_f64().is_none_or(|lo| x >= lo) && f["max"].as_f64().is_none_or(|hi| x <= hi)
}

/// An address of the form `name@host.tld`: at most 254 characters, no white
/// space or control characters, one `@`.
pub fn valid_email(s: &str) -> bool {
    if s.len() > 254 || s.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    let Some((local, domain)) = s.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && local.len() <= 64
        && !domain.contains('@')
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !domain.contains("..")
}

/// An `http` or `https` address of at most 2000 characters without
/// credentials, white space or control characters.
pub fn valid_url(s: &str) -> bool {
    s.len() <= 2000
        && !s.chars().any(|c| c.is_whitespace() || c.is_control())
        && url::Url::parse(s).is_ok_and(|u| {
            matches!(u.scheme(), "http" | "https")
                && u.host_str().is_some()
                && u.username().is_empty()
                && u.password().is_none()
        })
}

/// Rich text a person entered: the blocks of a workflow message, with text
/// of at most 4000 characters.
fn valid_rich_text(v: &Value) -> bool {
    validate_message_content(v, "value").is_ok()
}

/// The `initial` value of a field must fit its type (and its options).
fn check_initial(ty: &str, o: &Map<String, Value>, offered: &[String], p: &str) -> Res<()> {
    let Some(v) = o.get("initial").filter(|v| !v.is_null()) else {
        return Ok(());
    };
    let listed = |x: &Value| x.as_str().is_some_and(|s| offered.iter().any(|o| o == s));
    let distinct_list = |a: &Vec<Value>| a.iter().enumerate().all(|(i, x)| !a[..i].contains(x));
    let cap = o.get("max_selected").and_then(Value::as_u64).unwrap_or(100) as usize;
    let ok = match (ty, v) {
        ("short_text", Value::String(s)) => s.chars().count() <= 200,
        ("long_text", Value::String(s)) => s.chars().count() <= 4000,
        ("select" | "radio_buttons", x) => listed(x),
        ("multi_select" | "checkboxes", Value::Array(a)) => {
            a.len() <= cap && a.iter().all(listed) && distinct_list(a)
        }
        ("multi_person" | "multi_conversation", Value::Array(a)) => {
            a.len() <= cap
                && a.iter()
                    .all(|x| x.as_str().is_some_and(|s| (1..=100).contains(&s.len())))
                && distinct_list(a)
        }
        ("person" | "conversation", Value::String(s)) => (1..=100).contains(&s.len()),
        ("date", Value::String(s)) => valid_date(s),
        ("number", Value::Number(n)) => number_ok(n, &Value::Object(o.clone())),
        ("email", Value::String(s)) => valid_email(s),
        ("url", Value::String(s)) => valid_url(s),
        ("rich_text", x @ Value::Object(_)) => valid_rich_text(x),
        ("time", Value::String(s)) => super::elements::valid_time(s),
        ("checkbox", Value::Bool(_)) => true,
        _ => false,
    };
    if ok {
        Ok(())
    } else {
        err(p, "initial does not fit the field type")
    }
}

/// Checks `values` against `fields`: the clean values, or a message per field.
pub fn validate_values(
    fields: &Value,
    values: &Value,
    is_member: &dyn Fn(&str) -> bool,
    conv_kind: &dyn Fn(&str) -> Option<String>,
    file_ok: &dyn Fn(&str) -> bool,
) -> Result<Map<String, Value>, BTreeMap<String, String>> {
    let mut errs = BTreeMap::new();
    let Some(given) = values.as_object() else {
        errs.insert("values".to_owned(), "must be an object".to_owned());
        return Err(errs);
    };
    let list = fields.as_array().cloned().unwrap_or_default();
    for k in given.keys() {
        if !list.iter().any(|f| f["name"] == k.as_str()) {
            errs.insert(k.clone(), "unknown field".to_owned());
        }
    }
    let mut out = Map::new();
    for f in &list {
        let name = f["name"].as_str().unwrap_or_default();
        let required = f["required"].as_bool().unwrap_or(false);
        let v = given.get(name).filter(|v| !v.is_null());
        let ty = f["type"].as_str().unwrap_or_default();
        let options: Vec<&str> = f["options"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|o| o["value"].as_str())
            .collect();
        let cap = f["max_selected"].as_u64().unwrap_or(100) as usize;
        let empty = match v {
            None => true,
            Some(Value::String(s)) => s.trim().is_empty(),
            Some(Value::Array(a)) => a.is_empty(),
            Some(Value::Object(o)) => o
                .get("blocks")
                .and_then(Value::as_array)
                .is_some_and(Vec::is_empty),
            _ => false,
        };
        if empty {
            if required && ty != "checkbox" {
                errs.insert(name.to_owned(), "required".to_owned());
            }
            continue;
        }
        let v = v.expect("not empty");
        let res: Result<(), &str> = match (ty, v) {
            ("short_text", Value::String(s)) if s.chars().count() <= 200 => Ok(()),
            ("long_text", Value::String(s)) if s.chars().count() <= 4000 => Ok(()),
            ("short_text" | "long_text", Value::String(_)) => Err("too long"),
            ("select", Value::String(s)) if options.contains(&s.as_str()) => Ok(()),
            ("select", _) => Err("not one of the options"),
            ("multi_select", Value::Array(a))
                if a.len() <= cap
                    && a.iter()
                        .all(|x| x.as_str().is_some_and(|s| options.contains(&s))) =>
            {
                Ok(())
            }
            ("multi_select", _) => Err("not a list of options"),
            ("person", Value::String(s)) if is_member(s) => Ok(()),
            ("person", _) => Err("not a member of the workspace"),
            ("date", Value::String(s)) if valid_date(s) => Ok(()),
            ("date", _) => Err("use YYYY-MM-DD"),
            ("checkbox", Value::Bool(_)) => Ok(()),
            ("checkbox", _) => Err("true or false"),
            ("time", Value::String(s)) if super::elements::valid_time(s) => Ok(()),
            ("time", _) => Err("use HH:MM"),
            ("number", Value::Number(n)) if number_ok(n, f) => Ok(()),
            ("number", _) => Err("not a number within the limits"),
            ("email", Value::String(s)) if valid_email(s) => Ok(()),
            ("email", _) => Err("not an email address"),
            ("url", Value::String(s)) if valid_url(s) => Ok(()),
            ("url", _) => Err("not an http or https address"),
            ("file", Value::String(s)) if file_ok(s) => Ok(()),
            ("file", _) => Err("not a file you can use"),
            ("rich_text", x @ Value::Object(_)) if valid_rich_text(x) => Ok(()),
            ("rich_text", _) => Err("not valid rich text"),
            ("conversation", Value::String(s)) if conv_kind(s).is_some() => Ok(()),
            ("conversation", _) => Err("not a conversation you can see"),
            ("radio_buttons", Value::String(s)) if options.contains(&s.as_str()) => Ok(()),
            ("radio_buttons", _) => Err("not one of the options"),
            ("checkboxes", Value::Array(a))
                if a.iter()
                    .all(|x| x.as_str().is_some_and(|s| options.contains(&s)))
                    && distinct(a) =>
            {
                Ok(())
            }
            ("checkboxes", _) => Err("not a list of options"),
            ("multi_person", Value::Array(a))
                if a.len() <= cap
                    && distinct(a)
                    && a.iter().all(|x| x.as_str().is_some_and(is_member)) =>
            {
                Ok(())
            }
            ("multi_person", _) => Err("not a list of workspace members"),
            ("multi_conversation", Value::Array(a))
                if a.len() <= cap
                    && distinct(a)
                    && a.iter()
                        .all(|x| x.as_str().is_some_and(|s| conv_kind(s).is_some())) =>
            {
                Ok(())
            }
            ("multi_conversation", _) => Err("not a list of conversations you can see"),
            _ => Err("invalid"),
        };
        match res {
            Ok(()) => {
                out.insert(name.to_owned(), v.clone());
            }
            Err(m) => {
                errs.insert(name.to_owned(), m.to_owned());
            }
        }
    }
    if errs.is_empty() { Ok(out) } else { Err(errs) }
}

fn distinct(a: &[Value]) -> bool {
    a.iter().enumerate().all(|(i, x)| !a[..i].contains(x))
}

pub fn valid_date(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let (Ok(y), Ok(m), Ok(d)) = (
        s[..4].parse::<u32>(),
        s[5..7].parse::<u32>(),
        s[8..].parse::<u32>(),
    ) else {
        return false;
    };
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let days = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=days).contains(&d)
}

/// Validates the trigger and steps of a workflow.
pub fn validate_definition(trigger: &Value, steps: &Value) -> Res<()> {
    if trigger.to_string().len() + steps.to_string().len() > MAX_DEF_BYTES {
        return err("definition", "over 64 KiB");
    }
    validate_trigger(trigger)?;
    let list = steps
        .as_array()
        .ok_or_else(|| "steps: must be a list".to_owned())?;
    if list.len() > MAX_STEPS {
        return err("steps", &format!("at most {MAX_STEPS} steps"));
    }
    let mut total = 0;
    validate_steps(list, "steps", 0, &mut total)?;
    let channels = count_steps(list, "create_channel");
    if channels > MAX_CREATE_CHANNEL_STEPS {
        return err(
            "steps",
            &format!("at most {MAX_CREATE_CHANNEL_STEPS} create_channel steps, arms included"),
        );
    }
    Ok(())
}

/// Create-channel steps one definition may hold, both arms of an `if` counted.
pub const MAX_CREATE_CHANNEL_STEPS: usize = 3;

/// Channels one person's workflows may create in an hour.
pub const MAX_CHANNELS_PER_HOUR: i64 = 20;

/// How many steps of `kind` a list holds, the arms of `if` steps included.
fn count_steps(list: &[Value], kind: &str) -> usize {
    list.iter()
        .map(|s| {
            usize::from(s["type"] == kind)
                + ["then", "else"]
                    .iter()
                    .filter_map(|a| s[*a].as_array())
                    .map(|l| count_steps(l, kind))
                    .sum::<usize>()
        })
        .sum()
}

/// Validates a list of steps (the top level or the arm of an `if`).
fn validate_steps(list: &[Value], path: &str, depth: usize, total: &mut usize) -> Res<()> {
    for (i, s) in list.iter().enumerate() {
        *total += 1;
        if *total > MAX_TOTAL_STEPS {
            return err(
                "steps",
                &format!("at most {MAX_TOTAL_STEPS} steps in all, arms included"),
            );
        }
        validate_step(s, &format!("{path}[{i}]"), depth, total)?;
    }
    Ok(())
}

fn validate_trigger(t: &Value) -> Res<()> {
    let p = "trigger";
    let o = obj(t, p)?;
    let kind = o
        .get("kind")
        .and_then(Value::as_str)
        .ok_or_else(|| "trigger.kind: required".to_owned())?;
    match kind {
        "manual" => {
            only(o, &["kind", "conversations"], p)?;
            if let Some(c) = o.get("conversations") {
                let ok = c.as_array().is_some_and(|a| {
                    a.len() <= 20 && a.iter().all(|x| x.as_str().is_some_and(|s| !s.is_empty()))
                });
                if !ok {
                    return err(p, "conversations is a list of up to 20 ids");
                }
            }
        }
        "schedule" => {
            only(o, &["kind", "at", "recurrence"], p)?;
            match (o.get("at"), o.get("recurrence")) {
                (Some(a), None) if a.as_u64().is_some_and(|n| n > 0) => {}
                (None, Some(r)) if r.as_str().is_some_and(|r| RECURRENCES.contains(&r)) => {}
                _ => return err(p, "give `at` (microseconds) or a `recurrence`"),
            }
        }
        "member_joined" => {
            only(o, &["kind", "conversation"], p)?;
            text(o, "conversation", 1, 100, p)?;
        }
        "reaction_added" => {
            only(o, &["kind", "conversation", "emoji"], p)?;
            text(o, "conversation", 1, 100, p)?;
            opt_text(o, "emoji", 100, p)?;
        }
        "message_posted" => {
            only(o, &["kind", "conversation", "phrase"], p)?;
            text(o, "conversation", 1, 100, p)?;
            text(o, "phrase", 1, 100, p)?;
        }
        "channel_created" => only(o, &["kind"], p)?,
        "list_row_changed" => {
            only(o, &["kind", "list"], p)?;
            text(o, "list", 1, 100, p)?;
        }
        "webhook" => {
            only(o, &["kind", "variables"], p)?;
            let vars = o
                .get("variables")
                .and_then(Value::as_array)
                .ok_or_else(|| "trigger.variables: required list".to_owned())?;
            let names: Vec<&str> = vars.iter().filter_map(Value::as_str).collect();
            if vars.len() > 10
                || names.len() != vars.len()
                || names.iter().any(|n| !valid_name(n))
                || (1..names.len()).any(|i| names[..i].contains(&names[i]))
            {
                return err(p, "variables are up to 10 distinct names of a-z, 0-9 and _");
            }
        }
        _ => return err(p, "unknown trigger kind"),
    }
    Ok(())
}

fn target(o: &Map<String, Value>, key: &str, p: &str) -> Res<()> {
    let t = o.get(key).ok_or_else(|| format!("{p}.{key}: required"))?;
    let t = obj(t, &format!("{p}.{key}"))?;
    only(
        t,
        &["conversation", "user", "variable"],
        &format!("{p}.{key}"),
    )?;
    if t.len() != 1 || t.values().any(|v| v.as_str().is_none_or(str::is_empty)) {
        return err(
            &format!("{p}.{key}"),
            "give one of conversation, user or variable",
        );
    }
    Ok(())
}

/// A message step has `text` or `content`, not both.
fn text_or_content(o: &Map<String, Value>, p: &str) -> Res<()> {
    let content = o.get("content").filter(|c| !c.is_null());
    match (o.get("text").filter(|t| !t.is_null()), content) {
        (Some(_), Some(_)) => err(p, "give `text` or `content`, not both"),
        (None, Some(c)) => validate_message_content(c, &format!("{p}.content")),
        _ => text(o, "text", 1, 4000, p).map(|_| ()),
    }
}

fn validate_step(s: &Value, p: &str, depth: usize, total: &mut usize) -> Res<()> {
    let o = obj(s, p)?;
    let ty = o
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{p}.type: required"))?;
    match ty {
        "send_message" => {
            only(
                o,
                &["type", "to", "text", "content", "blocks", "buttons"],
                p,
            )?;
            target(o, "to", p)?;
            text_or_content(o, p)?;
            if let Some(b) = o.get("buttons") {
                validate_buttons(b, &format!("{p}.buttons"))?;
            }
            if let Some(b) = o.get("blocks").filter(|b| !b.is_null()) {
                crate::store::app_blocks::validate_display_blocks(b)
                    .map_err(|e| format!("{p}.blocks: {e}"))?;
            }
        }
        "form" => {
            only(o, &["type", "title", "fields", "submit_label", "to"], p)?;
            text(o, "title", 1, 80, p)?;
            opt_text(o, "submit_label", 25, p)?;
            if o.get("to")
                .is_some_and(|t| !matches!(t.as_str(), Some("trigger_user" | "owner")))
            {
                return err(p, "to is trigger_user or owner");
            }
            validate_fields(
                o.get("fields").unwrap_or(&Value::Null),
                &format!("{p}.fields"),
            )?;
        }
        "add_to_conversation" => {
            only(o, &["type", "conversation", "user", "variable"], p)?;
            text(o, "conversation", 1, 100, p)?;
            if o.contains_key("user") == o.contains_key("variable") {
                return err(p, "give `user` or `variable`");
            }
            opt_text(o, "user", 100, p)?;
            opt_text(o, "variable", 100, p)?;
        }
        "create_document" => {
            only(o, &["type", "template", "title"], p)?;
            text(o, "template", 1, 100, p)?;
            text(o, "title", 1, 200, p)?;
        }
        "add_list_row" => {
            only(o, &["type", "list", "values"], p)?;
            text(o, "list", 1, 100, p)?;
            obj(
                o.get("values").unwrap_or(&Value::Null),
                &format!("{p}.values"),
            )?;
        }
        "webhook" => {
            only(o, &["type", "url", "body", "map"], p)?;
            let url = text(o, "url", 1, 2048, p)?;
            let ok = url::Url::parse(&url).is_ok_and(|u| {
                matches!(u.scheme(), "http" | "https")
                    && u.username().is_empty()
                    && u.password().is_none()
            });
            if !ok {
                return err(
                    p,
                    "url is an absolute http or https URL without credentials",
                );
            }
            // Variables only in the path and query: never in the scheme, host
            // or port.
            let authority_end = url.find("://").map_or(0, |i| i + 3);
            let rest = &url[authority_end..];
            let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
            if url[..authority_end].contains("{{") || rest[..end].contains("{{") {
                return err(p, "url takes variables only in its path and query");
            }
            opt_text(o, "body", 4000, p)?;
            // The body is a JSON template: variables fill string values only.
            if let Some(b) = o.get("body").and_then(Value::as_str)
                && serde_json::from_str::<Value>(b).is_err()
            {
                return err(
                    p,
                    "body is a JSON document; variables go inside its strings",
                );
            }
            if let Some(m) = o.get("map") {
                let m = obj(m, &format!("{p}.map"))?;
                if m.len() > 10
                    || m.iter().any(|(k, v)| {
                        !valid_name(k)
                            || !v
                                .as_str()
                                .is_some_and(|s| s.is_empty() || s.starts_with('/'))
                    })
                {
                    return err(p, "map is up to 10 names to JSON pointers");
                }
            }
        }
        "app" => {
            only(o, &["type", "bot", "step", "as", "inputs"], p)?;
            text(o, "bot", 1, 100, p)?;
            let step = text(o, "step", 1, 40, p)?;
            if !valid_name(&step) {
                return err(p, "step is a name of a-z, 0-9 and _");
            }
            if let Some(a) = o.get("as")
                && !a.as_str().is_some_and(valid_name)
            {
                return err(p, "as is a name of a-z, 0-9 and _");
            }
            let inputs = obj(
                o.get("inputs").unwrap_or(&Value::Null),
                &format!("{p}.inputs"),
            )?;
            if inputs.len() > MAX_APP_FIELDS
                || inputs.iter().any(|(k, v)| {
                    !valid_name(k) || !v.as_str().is_some_and(|s| s.chars().count() <= 2000)
                })
            {
                return err(
                    p,
                    "inputs are up to 20 names to texts of at most 2000 characters",
                );
            }
        }
        "wait" => {
            only(o, &["type", "seconds"], p)?;
            if !o
                .get("seconds")
                .and_then(Value::as_u64)
                .is_some_and(|n| (1..=2_592_000).contains(&n))
            {
                return err(p, "seconds is 1 to 2592000");
            }
        }
        "condition" => {
            only(o, &["type", "variable", "equals", "contains"], p)?;
            text(o, "variable", 1, 100, p)?;
            if o.contains_key("equals") == o.contains_key("contains") {
                return err(p, "give `equals` or `contains`");
            }
            let k = if o.contains_key("equals") {
                "equals"
            } else {
                "contains"
            };
            text(o, k, 0, 200, p)?;
        }
        "reply_in_thread" => {
            only(
                o,
                &["type", "text", "content", "conversation", "message_ts"],
                p,
            )?;
            text_or_content(o, p)?;
            opt_text(o, "conversation", 100, p)?;
            opt_text(o, "message_ts", 100, p)?;
        }
        "create_channel" => {
            only(o, &["type", "name", "private", "topic"], p)?;
            text(o, "name", 1, 80, p)?;
            opt_text(o, "topic", MAX_TOPIC, p)?;
            if o.get("private").is_some_and(|v| !v.is_boolean()) {
                return err(p, "private is true or false");
            }
        }
        "set_topic" => {
            only(o, &["type", "topic", "conversation"], p)?;
            text(o, "topic", 0, MAX_TOPIC, p)?;
            opt_text(o, "conversation", 100, p)?;
        }
        "add_reaction" => {
            only(o, &["type", "emoji", "conversation", "message_ts"], p)?;
            text(o, "emoji", 1, 64, p)?;
            opt_text(o, "conversation", 100, p)?;
            opt_text(o, "message_ts", 100, p)?;
        }
        "update_list_row" => {
            only(o, &["type", "list", "row", "values"], p)?;
            text(o, "list", 1, 100, p)?;
            text(o, "row", 1, 100, p)?;
            obj(
                o.get("values").unwrap_or(&Value::Null),
                &format!("{p}.values"),
            )?;
        }
        "if" => {
            only(
                o,
                &["type", "variable", "equals", "contains", "then", "else"],
                p,
            )?;
            if depth >= MAX_IF_DEPTH {
                return err(p, &format!("if nests at most {MAX_IF_DEPTH} levels"));
            }
            text(o, "variable", 1, 100, p)?;
            if o.contains_key("equals") == o.contains_key("contains") {
                return err(p, "give `equals` or `contains`");
            }
            text(
                o,
                if o.contains_key("equals") {
                    "equals"
                } else {
                    "contains"
                },
                0,
                200,
                p,
            )?;
            for arm in ["then", "else"] {
                match o.get(arm) {
                    None if arm == "else" => {}
                    None => return err(p, "then is required"),
                    Some(v) => {
                        let list = v
                            .as_array()
                            .filter(|a| (1..=MAX_ARM_STEPS).contains(&a.len()))
                            .ok_or_else(|| {
                                format!("{p}.{arm}: a list of 1 to {MAX_ARM_STEPS} steps")
                            })?;
                        validate_steps(list, &format!("{p}.{arm}"), depth + 1, total)?;
                    }
                }
            }
        }
        _ => return err(p, "unknown step type"),
    }
    Ok(())
}

/// Inputs or outputs of an app step.
pub const MAX_APP_FIELDS: usize = 20;
/// Buttons on one message of a `send_message` step.
pub const MAX_BUTTONS: usize = 5;

/// The `buttons` of a `send_message` step: 1 to 5 distinct ids with labels.
fn validate_buttons(b: &Value, p: &str) -> Res<()> {
    let list = b
        .as_array()
        .filter(|a| (1..=MAX_BUTTONS).contains(&a.len()))
        .ok_or_else(|| format!("{p}: a list of 1 to {MAX_BUTTONS} buttons"))?;
    let mut seen = std::collections::BTreeSet::new();
    for (n, x) in list.iter().enumerate() {
        let q = format!("{p}[{n}]");
        let o = obj(x, &q)?;
        only(o, &["id", "label"], &q)?;
        let id = text(o, "id", 1, 64, &q)?;
        if !valid_button_id(&id) || !seen.insert(id) {
            return err(&q, "id is 1 to 64 letters, digits, _ - . and unique");
        }
        text(o, "label", 1, 30, &q)?;
    }
    Ok(())
}

fn valid_button_id(id: &str) -> bool {
    id.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// The app steps a list of steps uses, arms included: `(bot, step)`.
pub fn app_steps(list: &[Value], out: &mut Vec<(String, String, Value)>) {
    for s in list {
        if s["type"] == "app" {
            out.push((
                s["bot"].as_str().unwrap_or_default().to_owned(),
                s["step"].as_str().unwrap_or_default().to_owned(),
                s["inputs"].clone(),
            ));
        }
        for arm in ["then", "else"] {
            if let Some(l) = s[arm].as_array() {
                app_steps(l, out);
            }
        }
    }
}

/// Characters of a channel topic.
pub const MAX_TOPIC: usize = 250;

/// Flattens a definition's steps into the program a run executes: an `if`
/// becomes the test (`_else` is where its false arm starts), its `then` arm,
/// a `jump` over the `else` arm, and the `else` arm. Every step carries its
/// place in the definition as `_path` (`2`, `2.then.0`). Pure and
/// deterministic, so a run's cursor stays valid over restarts.
pub fn compile(steps: &[Value]) -> Vec<Value> {
    fn emit(steps: &[Value], prefix: &str, out: &mut Vec<Value>) {
        for (n, s) in steps.iter().enumerate() {
            let path = if prefix.is_empty() {
                n.to_string()
            } else {
                format!("{prefix}.{n}")
            };
            if s["type"] != "if" {
                let mut s = s.clone();
                s["_path"] = Value::String(path);
                out.push(s);
                continue;
            }
            let at = out.len();
            out.push(Value::Null);
            let arm = |k: &str| s[k].as_array().cloned().unwrap_or_default();
            emit(&arm("then"), &format!("{path}.then"), out);
            let jump_at = out.len();
            out.push(Value::Null);
            let else_at = out.len();
            emit(&arm("else"), &format!("{path}.else"), out);
            let end = out.len();
            let mut test = s.clone();
            test["_path"] = Value::String(path);
            test["_else"] = Value::from(else_at);
            if let Some(o) = test.as_object_mut() {
                o.remove("then");
                o.remove("else");
            }
            out[at] = test;
            out[jump_at] = serde_json::json!({ "type": "jump", "to": end });
        }
    }
    let mut out = vec![];
    emit(steps, "", &mut out);
    out
}

/// The text of a variable value.
pub fn value_text(v: &Value) -> String {
    let s = match v {
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Array(a) => a.iter().map(value_text).collect::<Vec<_>>().join(", "),
        _ => String::new(),
    };
    cap(&s)
}

/// At most [`MAX_VALUE_CHARS`] characters.
pub fn cap(s: &str) -> String {
    s.chars().take(MAX_VALUE_CHARS).collect()
}

/// Like [`render`], with each value percent-encoded (for a URL).
pub fn render_url(template: &str, vars: &Map<String, Value>) -> String {
    render_with(template, vars, &|v| {
        let mut out = String::new();
        for b in v.bytes() {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                out.push(b as char);
            } else {
                out.push_str(&format!("%{b:02X}"));
            }
        }
        out
    })
}

/// Renders a JSON template: variables become the content of JSON strings,
/// never spliced text. `None` when the template is not JSON.
pub fn render_json(template: &str, vars: &Map<String, Value>) -> Option<String> {
    fn walk(v: &Value, vars: &Map<String, Value>) -> Value {
        match v {
            Value::String(s) => Value::String(render(s, vars)),
            Value::Array(a) => Value::Array(a.iter().map(|x| walk(x, vars)).collect()),
            Value::Object(o) => {
                Value::Object(o.iter().map(|(k, x)| (k.clone(), walk(x, vars))).collect())
            }
            other => other.clone(),
        }
    }
    let v: Value = serde_json::from_str(template).ok()?;
    Some(walk(&v, vars).to_string())
}

/// Ids a mention or a conversation inline of a workflow message may take
/// from a variable: values the engine sets, never ones a caller supplies.
const ID_TEMPLATES: &[&str] = &[
    "{{trigger.user}}",
    "{{trigger.conversation}}",
    "{{channel.id}}",
    "{{owner}}",
];
/// Characters of the plain text of one workflow message.
const MAX_CONTENT_CHARS: usize = 4000;
/// Bytes of the JSON of one workflow message's `content`.
const MAX_CONTENT_BYTES: usize = 16 * 1024;

/// Checks the `content` of a `send_message` or `reply_in_thread` step: rich
/// text of paragraphs, headings, quotes, lists, code and dividers. Text
/// inlines may hold `{{variables}}` (they stay text when rendered); user and
/// conversation inlines may take their id from the variables the engine sets;
/// links are literal addresses.
pub fn validate_message_content(v: &Value, path: &str) -> Res<()> {
    use parla_protocol::Content;
    let o = obj(v, path)?;
    only(o, &["blocks"], path)?;
    if serde_json::to_string(v).map_or(true, |j| j.len() > MAX_CONTENT_BYTES) {
        return err(path, "content is at most 16 KiB");
    }
    let c: Content = serde_json::from_value(v.clone())
        .map_err(|_| format!("{path}: blocks and inlines of rich text"))?;
    if c.blocks.is_empty() || c.blocks.len() > 20 {
        return err(path, "1 to 20 blocks");
    }
    let mut chars = 0;
    check_blocks(&c.blocks, 0, path, &mut chars)?;
    if chars > MAX_CONTENT_CHARS {
        return err(
            path,
            &format!("at most {MAX_CONTENT_CHARS} characters of text"),
        );
    }
    Ok(())
}

fn check_blocks(
    blocks: &[parla_protocol::Block],
    depth: usize,
    p: &str,
    chars: &mut usize,
) -> Res<()> {
    use parla_protocol::Block;
    if depth > 2 {
        return err(p, "blocks nest at most 2 levels");
    }
    for (n, b) in blocks.iter().enumerate() {
        let q = format!("{p}.blocks[{n}]");
        match b {
            Block::Paragraph { inlines } => check_inlines(inlines, &q, chars)?,
            Block::Heading { inlines, level } => {
                if !(1..=3).contains(level) {
                    return err(&q, "heading level is 1 to 3");
                }
                check_inlines(inlines, &q, chars)?;
            }
            Block::Quote { blocks } => check_blocks(blocks, depth + 1, &q, chars)?,
            Block::Code { text, .. } => *chars += text.chars().count(),
            Block::List { items, .. } => {
                for it in items {
                    check_inlines(&it.inlines, &q, chars)?;
                }
            }
            Block::Divider {} => {}
            _ => {
                return err(
                    &q,
                    "a block is a paragraph, heading, quote, code, list or divider",
                );
            }
        }
    }
    Ok(())
}

fn check_inlines(inlines: &[parla_protocol::Inline], p: &str, chars: &mut usize) -> Res<()> {
    use parla_protocol::Inline;
    for i in inlines {
        match i {
            Inline::Text { text, .. } => *chars += text.chars().count(),
            Inline::Link { url, inlines } => {
                let ok = ["http://", "https://", "mailto:"].iter().any(|s| {
                    url.len() > s.len()
                        && url
                            .get(..s.len())
                            .is_some_and(|h| h.eq_ignore_ascii_case(s))
                });
                if !ok || url.contains("{{") {
                    return err(p, "a link is a literal http, https or mailto address");
                }
                check_inlines(inlines, p, chars)?;
            }
            Inline::User { id } | Inline::Conversation { id } => {
                let fine = if id.contains("{{") {
                    ID_TEMPLATES.contains(&id.as_str())
                } else {
                    (1..=100).contains(&id.len())
                };
                if !fine {
                    return err(
                        p,
                        "an id is literal or one of {{trigger.user}}, {{trigger.conversation}}, {{channel.id}}, {{owner}}",
                    );
                }
            }
            Inline::UserGroup { id } => {
                if id.is_empty() || id.len() > 100 || id.contains("{{") {
                    return err(p, "a user group id is literal");
                }
            }
            Inline::Broadcast { .. }
            | Inline::Emoji { .. }
            | Inline::Date { .. }
            | Inline::LineBreak {} => {}
            Inline::Unknown(_) => return err(p, "unknown inline type"),
        }
    }
    Ok(())
}

/// A `content` with its variables filled: text inlines hold the values as
/// plain text, and the ids of user and conversation inlines come from the
/// variables. Nothing a value holds is parsed again.
pub fn render_content(v: &Value, vars: &Map<String, Value>) -> Value {
    match v {
        Value::Array(a) => Value::Array(a.iter().map(|x| render_content(x, vars)).collect()),
        Value::Object(o) => {
            let ty = o.get("type").and_then(Value::as_str);
            let mut out = Map::new();
            for (k, x) in o {
                let fill = match (ty, k.as_str()) {
                    (Some("text"), "text") | (Some("user" | "conversation"), "id") => {
                        x.as_str().map(|t| Value::String(render(t, vars)))
                    }
                    _ => None,
                };
                out.insert(k.clone(), fill.unwrap_or_else(|| render_content(x, vars)));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

/// Whether a rendered `content` shows anything: text that is not blank, a
/// mention, a code block and so on.
pub fn content_has_text(v: &Value) -> bool {
    match v {
        Value::Array(a) => a.iter().any(content_has_text),
        Value::Object(o) => match o.get("type").and_then(Value::as_str) {
            Some("text") => o
                .get("text")
                .and_then(Value::as_str)
                .is_some_and(|t| !t.trim().is_empty()),
            Some("code") => o
                .get("text")
                .and_then(Value::as_str)
                .is_some_and(|t| !t.trim().is_empty()),
            Some("user" | "conversation" | "user_group" | "broadcast" | "emoji" | "date") => {
                !matches!(o.get("id").and_then(Value::as_str), Some(""))
            }
            _ => o.values().any(content_has_text),
        },
        _ => false,
    }
}

/// Replaces `{{name}}` with the variable; unknown names are empty.
pub fn render(template: &str, vars: &Map<String, Value>) -> String {
    render_with(template, vars, &|v| v.to_owned())
}

fn render_with(template: &str, vars: &Map<String, Value>, f: &dyn Fn(&str) -> String) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(i) = rest.find("{{") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        match after.find("}}") {
            Some(j) => {
                let name = after[..j].trim();
                if let Some(v) = vars.get(name) {
                    out.push_str(&f(&value_text(v)));
                }
                rest = &after[j + 2..];
            }
            None => {
                out.push_str(&rest[i..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn renders_known_and_unknown_names() {
        let v = json!({ "a": "x", "n": 3, "t": true })
            .as_object()
            .unwrap()
            .clone();
        assert_eq!(
            render("{{a}}-{{ n }}-{{t}}-[{{zz}}]-{{open", &v),
            "x-3-true-[]-{{open"
        );
    }

    #[test]
    fn dates() {
        assert!(valid_date("2030-02-03") && valid_date("2024-02-29"));
        assert!(!valid_date("2023-02-29") && !valid_date("tomorrow") && !valid_date("2030-13-01"));
    }
}
