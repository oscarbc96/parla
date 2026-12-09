//! Interactive control kinds of messages and the matching form fields of
//! modals (protocol 9.9.4, 9.12): definition rules and submission checks.
//! Pure functions; what the database knows (who is a member, which
//! conversations a person sees) comes in through closures.

use serde_json::{Map, Value};

type Res<T> = Result<T, String>;

/// Every control kind a message may carry.
pub const KINDS: &[&str] = &[
    "button",
    "select",
    "multi_select",
    "person_picker",
    "conversation_picker",
    "date_picker",
    "time_picker",
    "overflow",
    "checkboxes",
    "radio_buttons",
];

/// Conversation kinds a conversation picker may be limited to.
const CONV_KINDS: &[&str] = &["channel", "private", "direct", "group"];

const MAX_PICKS: u64 = 100;

/// Whether `kind` is one of the kinds added after `button` and `select`.
pub fn is_new_kind(kind: &str) -> bool {
    KINDS.contains(&kind) && !matches!(kind, "button" | "select")
}

/// The error for a kind that is not one of ours; the name is trimmed and
/// printable so the message is safe to show.
pub fn unknown_kind(kind: Option<&str>) -> String {
    let shown: String = kind
        .unwrap_or("(none)")
        .chars()
        .filter(|c| c.is_ascii_graphic())
        .take(30)
        .collect();
    format!(
        "unknown control kind `{shown}`; a control is one of: {}",
        KINDS.join(", ")
    )
}

/// `HH:MM`, 00:00 to 23:59.
pub fn valid_time(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 5
        && b[2] == b':'
        && b[..2].iter().chain(&b[3..]).all(u8::is_ascii_digit)
        && s[..2].parse::<u8>().is_ok_and(|h| h < 24)
        && s[3..].parse::<u8>().is_ok_and(|m| m < 60)
}

fn chars(v: &Value, min: usize, max: usize) -> bool {
    v.as_str()
        .is_some_and(|s| (min..=max).contains(&s.chars().count()))
}

/// Checks a list of `{ value, label, description? }` options and returns the
/// values. `min`..=`max` options, values unique.
pub fn validate_options(
    o: &Map<String, Value>,
    min: usize,
    max: usize,
    path: &str,
) -> Res<Vec<String>> {
    let arr = o
        .get("options")
        .and_then(Value::as_array)
        .filter(|a| (min..=max).contains(&a.len()))
        .ok_or_else(|| format!("{path}.options: {min} to {max} options"))?;
    let mut seen = Vec::with_capacity(arr.len());
    for (j, opt) in arr.iter().enumerate() {
        let q = format!("{path}.options[{j}]");
        let oo = opt
            .as_object()
            .ok_or_else(|| format!("{q}: must be an object"))?;
        if let Some(k) = oo
            .keys()
            .find(|k| !matches!(k.as_str(), "value" | "label" | "description"))
        {
            return Err(format!("{q}: unknown field `{k}`"));
        }
        if !oo.get("value").is_some_and(|v| chars(v, 1, 200)) {
            return Err(format!("{q}.value: 1 to 200 characters"));
        }
        if !oo.get("label").is_some_and(|v| chars(v, 1, 75)) {
            return Err(format!("{q}.label: 1 to 75 characters"));
        }
        if oo
            .get("description")
            .is_some_and(|v| !v.is_null() && !chars(v, 0, 75))
        {
            return Err(format!("{q}.description: at most 75 characters"));
        }
        let v = oo["value"].as_str().unwrap_or_default().to_owned();
        if seen.contains(&v) {
            return Err(format!("{q}.value: duplicate value"));
        }
        seen.push(v);
    }
    Ok(seen)
}

/// `max_selected`: 1 to 100.
fn max_selected(o: &Map<String, Value>, path: &str) -> Res<Option<u64>> {
    match o.get("max_selected") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_u64()
            .filter(|n| (1..=MAX_PICKS).contains(n))
            .map(Some)
            .ok_or_else(|| format!("{path}.max_selected: 1 to {MAX_PICKS}")),
    }
}

fn id_list(v: &Value, max: u64, path: &str) -> Res<()> {
    let ok = v.as_array().is_some_and(|a| {
        a.len() as u64 <= max
            && a.iter().all(|x| chars(x, 1, 100))
            && a.iter().enumerate().all(|(i, x)| !a[..i].contains(x))
    });
    if ok {
        Ok(())
    } else {
        Err(format!(
            "{path}.initial: a list of at most {max} distinct ids"
        ))
    }
}

/// The `initial` of an option-list control: values offered, distinct.
fn initial_options(o: &Map<String, Value>, offered: &[String], cap: u64, path: &str) -> Res<()> {
    let Some(v) = o.get("initial").filter(|v| !v.is_null()) else {
        return Ok(());
    };
    let ok = v.as_array().is_some_and(|a| {
        a.len() as u64 <= cap
            && a.iter()
                .all(|x| x.as_str().is_some_and(|s| offered.iter().any(|o| o == s)))
            && a.iter().enumerate().all(|(i, x)| !a[..i].contains(x))
    });
    if ok {
        Ok(())
    } else {
        Err(format!(
            "{path}.initial: distinct values among the options, at most {cap}"
        ))
    }
}

fn only(o: &Map<String, Value>, allowed: &[&str], path: &str) -> Res<()> {
    match o.keys().find(|k| !allowed.contains(&k.as_str())) {
        Some(k) => Err(format!("{path}: unknown field `{k}`")),
        None => Ok(()),
    }
}

/// Validates a control of one of the new kinds, as it sits in an `actions`
/// block (`id` and `confirm` are checked by the caller).
pub fn validate_element(e: &Value, path: &str) -> Res<()> {
    let o = e
        .as_object()
        .ok_or_else(|| format!("{path}: must be an object"))?;
    let kind = o.get("type").and_then(Value::as_str).unwrap_or_default();
    let common = ["type", "id", "confirm", "placeholder"];
    let allow = |extra: &[&str]| -> Res<()> {
        let all: Vec<&str> = common.iter().chain(extra).copied().collect();
        only(o, &all, path)
    };
    if o.get("placeholder")
        .is_some_and(|v| !v.is_null() && !chars(v, 0, 75))
    {
        return Err(format!("{path}.placeholder: at most 75 characters"));
    }
    match kind {
        "multi_select" => {
            allow(&["options", "max_selected", "initial"])?;
            let offered = validate_options(o, 1, 100, path)?;
            let cap = max_selected(o, path)?.unwrap_or(MAX_PICKS);
            initial_options(o, &offered, cap, path)
        }
        "checkboxes" => {
            allow(&["options", "initial"])?;
            let offered = validate_options(o, 1, 10, path)?;
            initial_options(o, &offered, 10, path)
        }
        "radio_buttons" => {
            allow(&["options", "initial"])?;
            let offered = validate_options(o, 1, 10, path)?;
            match o.get("initial").filter(|v| !v.is_null()) {
                None => Ok(()),
                Some(v) if v.as_str().is_some_and(|s| offered.iter().any(|x| x == s)) => Ok(()),
                Some(_) => Err(format!("{path}.initial: one of the options")),
            }
        }
        "overflow" => {
            allow(&["options"])?;
            validate_options(o, 2, 5, path).map(|_| ())
        }
        "date_picker" => {
            allow(&["initial"])?;
            match o.get("initial").filter(|v| !v.is_null()) {
                None => Ok(()),
                Some(v) if v.as_str().is_some_and(valid_date) => Ok(()),
                Some(_) => Err(format!("{path}.initial: use YYYY-MM-DD")),
            }
        }
        "time_picker" => {
            allow(&["initial"])?;
            match o.get("initial").filter(|v| !v.is_null()) {
                None => Ok(()),
                Some(v) if v.as_str().is_some_and(valid_time) => Ok(()),
                Some(_) => Err(format!("{path}.initial: use HH:MM")),
            }
        }
        "person_picker" | "conversation_picker" => {
            let conv = kind == "conversation_picker";
            allow(if conv {
                &["multiple", "max_selected", "initial", "include"]
            } else {
                &["multiple", "max_selected", "initial"]
            })?;
            let multiple = match o.get("multiple") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(b)) => *b,
                Some(_) => return Err(format!("{path}.multiple: true or false")),
            };
            let cap = max_selected(o, path)?;
            if cap.is_some() && !multiple {
                return Err(format!("{path}.max_selected: only with multiple"));
            }
            if let Some(v) = o.get("initial").filter(|v| !v.is_null()) {
                if multiple {
                    id_list(v, cap.unwrap_or(MAX_PICKS), path)?;
                } else if !chars(v, 1, 100) {
                    return Err(format!("{path}.initial: one id"));
                }
            }
            if let Some(v) = o.get("include").filter(|v| !v.is_null()) {
                let ok = v.as_array().is_some_and(|a| {
                    !a.is_empty()
                        && a.iter()
                            .all(|x| x.as_str().is_some_and(|s| CONV_KINDS.contains(&s)))
                        && a.iter().enumerate().all(|(i, x)| !a[..i].contains(x))
                });
                if !ok {
                    return Err(format!(
                        "{path}.include: distinct conversation kinds among {}",
                        CONV_KINDS.join(", ")
                    ));
                }
            }
            Ok(())
        }
        _ => Err(unknown_kind(Some(kind))),
    }
}

/// What a person chose, as the bot is told.
#[derive(Debug, Clone, PartialEq)]
pub struct Picked {
    pub kind: &'static str,
    pub value: String,
    pub values: Option<Vec<String>>,
}

/// What the database knows, for the checks of a submission.
pub struct Lookup<'a> {
    /// An active member of the workspace.
    pub is_member: &'a dyn Fn(&str) -> bool,
    /// The kind of a conversation the acting person can see, else `None`.
    pub conv_kind: &'a dyn Fn(&str) -> Option<String>,
}

fn static_kind(k: &str) -> &'static str {
    KINDS.iter().find(|x| **x == k).copied().unwrap_or("button")
}

fn offered(e: &Value) -> Vec<&str> {
    e["options"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|o| o["value"].as_str())
        .collect()
}

fn distinct(v: &[String]) -> bool {
    v.iter().enumerate().all(|(i, x)| !v[..i].contains(x))
}

/// Checks a click on a control of a new kind against its definition.
pub fn check_click(
    e: &Value,
    value: Option<&str>,
    values: Option<&[String]>,
    lk: &Lookup,
) -> Res<Picked> {
    let kind = static_kind(e["type"].as_str().unwrap_or_default());
    let multiple = match kind {
        "multi_select" | "checkboxes" => true,
        "person_picker" | "conversation_picker" => e["multiple"].as_bool().unwrap_or(false),
        _ => false,
    };
    let include: Vec<&str> = e["include"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let one_ok = |v: &str| -> bool {
        match kind {
            "multi_select" | "checkboxes" | "radio_buttons" | "overflow" => offered(e).contains(&v),
            "date_picker" => valid_date(v),
            "time_picker" => valid_time(v),
            "person_picker" => (lk.is_member)(v),
            "conversation_picker" => (lk.conv_kind)(v)
                .is_some_and(|k| include.is_empty() || include.contains(&k.as_str())),
            _ => false,
        }
    };
    if multiple {
        if value.is_some() {
            return Err("this control takes `values`, not `value`".into());
        }
        let vals = values.ok_or("this control takes `values`")?;
        let cap = match kind {
            "checkboxes" => 10,
            _ => e["max_selected"].as_u64().unwrap_or(MAX_PICKS),
        };
        if vals.len() as u64 > cap {
            return Err(format!("at most {cap} values"));
        }
        if !distinct(vals) {
            return Err("values are repeated".into());
        }
        if !vals.iter().all(|v| one_ok(v)) {
            return Err("a value is not allowed for this control".into());
        }
        Ok(Picked {
            kind,
            value: String::new(),
            values: Some(vals.to_vec()),
        })
    } else {
        if values.is_some() {
            return Err("this control takes `value`, not `values`".into());
        }
        let v = value.ok_or("this control takes a `value`")?;
        if !one_ok(v) {
            return Err("value is not allowed for this control".into());
        }
        Ok(Picked {
            kind,
            value: v.to_owned(),
            values: None,
        })
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn times() {
        assert!(valid_time("00:00") && valid_time("23:59"));
        assert!(!valid_time("24:00") && !valid_time("9:30") && !valid_time("12:60"));
        assert!(!valid_time("12-30") && !valid_time("ab:cd"));
    }

    #[test]
    fn overflow_has_two_to_five_options() {
        let opt = |n: usize| {
            json!({ "type": "overflow", "id": "o", "options":
                (0..n).map(|i| json!({ "value": format!("v{i}"), "label": "L" })).collect::<Vec<_>>() })
        };
        assert!(validate_element(&opt(1), "e").is_err());
        assert!(validate_element(&opt(2), "e").is_ok());
        assert!(validate_element(&opt(5), "e").is_ok());
        assert!(validate_element(&opt(6), "e").is_err());
    }
}
