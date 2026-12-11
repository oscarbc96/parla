//! The shared view-tree vectors (`crates/plugins/parla_client_plugin_api/tests/fixtures/
//! view-trees`, format in its README): `validate` gives each file's verdict
//! and rule, and `measure` its size.

use std::path::PathBuf;

use client_plugin_view::*;
use serde_json::Value;

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../parla_client_plugin_api/tests/fixtures/view-trees")
}

fn s(v: &Value, k: &str) -> String {
    v.get(k)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}
fn os(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).map(str::to_owned)
}
fn b(v: &Value, k: &str) -> bool {
    v.get(k).and_then(Value::as_bool).unwrap_or(false)
}
fn ou32(v: &Value, k: &str) -> Option<u32> {
    v.get(k).and_then(Value::as_u64).map(|n| n as u32)
}
fn list(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}
fn strs(v: &Value) -> Vec<String> {
    list(v).map(|x| x.as_str().unwrap().to_owned()).collect()
}
fn text(v: &Value) -> String {
    v.as_str().unwrap().to_owned()
}
fn tone(v: &Value) -> Tone {
    match v.as_str().unwrap_or("accent") {
        "accent" => Tone::Accent,
        "success" => Tone::Success,
        "warning" => Tone::Warning,
        "danger" => Tone::Danger,
        "info" => Tone::Info,
        "muted" => Tone::Muted,
        t => panic!("tone {t}"),
    }
}
fn text_input(v: &Value) -> TextInput {
    TextInput {
        label: s(v, "label"),
        value: s(v, "value"),
        placeholder: os(v, "placeholder"),
    }
}
fn select_input(v: &Value) -> SelectInput {
    SelectInput {
        label: s(v, "label"),
        options: list(&v["options"])
            .map(|c| Choice {
                value: s(c, "value"),
                label: s(c, "label"),
            })
            .collect(),
        value: os(v, "value"),
    }
}
fn toggle(v: &Value) -> ToggleInput {
    ToggleInput {
        label: s(v, "label"),
        checked: b(v, "checked"),
    }
}
fn picker(v: &Value) -> Picker {
    Picker {
        label: s(v, "label"),
    }
}

fn kind(v: &Value) -> NodeKind {
    if let Some(name) = v.as_str() {
        return match name {
            "column" => NodeKind::Column,
            "row" => NodeKind::Row,
            "card" => NodeKind::Card,
            "divider" => NodeKind::Divider,
            "spacer" => NodeKind::Spacer,
            "split" => NodeKind::Split(SplitBlock::default()),
            "form" => NodeKind::Form,
            "spinner" => NodeKind::Spinner,
            "skeleton" => NodeKind::Skeleton,
            k => panic!("unknown unit kind {k}"),
        };
    }
    let (name, p) = v.as_object().unwrap().iter().next().unwrap();
    match name.as_str() {
        "grid" => NodeKind::Grid(p.as_u64().unwrap() as u8),
        "tabs" => NodeKind::Tabs(strs(p)),
        "heading" => NodeKind::Heading(text(p)),
        "label" => NodeKind::Label(text(p)),
        "caption" => NodeKind::Caption(text(p)),
        "chip" => NodeKind::Chip(text(p)),
        "text" => NodeKind::Text(
            list(p)
                .map(|sp| Span {
                    text: s(sp, "text"),
                    bold: b(sp, "bold"),
                    italic: b(sp, "italic"),
                    code: b(sp, "code"),
                    link: os(sp, "link"),
                })
                .collect(),
        ),
        "code" => NodeKind::Code(CodeBlock {
            text: s(p, "text"),
            language: os(p, "language"),
            line_numbers: b(p, "line-numbers"),
            highlight: None,
        }),
        "split" => NodeKind::Split(SplitBlock {
            side_start: b(p, "side-start"),
            resizable: b(p, "resizable"),
        }),
        "diff" => NodeKind::Diff(DiffBlock {
            split: b(p, "split"),
            title: os(p, "title"),
            viewed: p.get("viewed").and_then(Value::as_bool),
            hunks: list(&p["hunks"])
                .map(|h| DiffHunk {
                    header: s(h, "header"),
                    hidden_before: ou32(h, "hidden-before").unwrap_or(0),
                    notes: list(&h["notes"])
                        .map(|n| DiffNote {
                            line: ou32(n, "line").unwrap_or(0),
                            author: s(n, "author"),
                            body: s(n, "body"),
                            when: s(n, "when"),
                        })
                        .collect(),
                    lines: list(&h["lines"])
                        .map(|l| DiffLine {
                            kind: match l.get("kind").and_then(Value::as_str) {
                                Some("added") => DiffLineKind::Added,
                                Some("removed") => DiffLineKind::Removed,
                                _ => DiffLineKind::Context,
                            },
                            text: s(l, "text"),
                        })
                        .collect(),
                })
                .collect(),
        }),
        "table" => NodeKind::Table(TableBlock {
            columns: strs(&p["columns"]),
            rows: list(&p["rows"]).map(strs).collect(),
            selectable: b(p, "selectable"),
            load_more: b(p, "load-more"),
        }),
        "list" => NodeKind::List(ListBlock {
            selectable: b(p, "selectable"),
            load_more: b(p, "load-more"),
        }),
        "tree" => NodeKind::Tree(TreeBlock {
            filter: os(p, "filter"),
            entries: list(&p["entries"])
                .map(|e| TreeEntry {
                    label: s(e, "label"),
                    depth: e.get("depth").and_then(Value::as_u64).unwrap_or(0) as u16,
                    expandable: b(e, "expandable"),
                    expanded: b(e, "expanded"),
                    selected: b(e, "selected"),
                    checked: e.get("checked").and_then(Value::as_bool),
                    note: os(e, "note"),
                })
                .collect(),
        }),
        "stat" => NodeKind::Stat(StatBlock {
            label: s(p, "label"),
            value: s(p, "value"),
            note: os(p, "note"),
        }),
        "progress" => NodeKind::Progress(ProgressBlock {
            value: p.get("value").and_then(Value::as_f64).map(|v| v as f32),
            label: os(p, "label"),
        }),
        "badge" => NodeKind::Badge(BadgeBlock {
            text: s(p, "text"),
            tone: tone(&p["tone"]),
        }),
        "avatar" => NodeKind::Avatar(AvatarBlock {
            name: s(p, "name"),
            url: os(p, "url"),
        }),
        "image" => NodeKind::Image(ImageBlock {
            src: s(p, "src"),
            alt: s(p, "alt"),
            width: ou32(p, "width"),
            height: ou32(p, "height"),
        }),
        "icon" => NodeKind::Icon(IconBlock {
            name: s(p, "name"),
            label: s(p, "label"),
            tone: p.get("tone").map(tone),
        }),
        "input" => NodeKind::Input(text_input(p)),
        "textarea" => NodeKind::Textarea(text_input(p)),
        "select" => NodeKind::Select(select_input(p)),
        "segmented" => NodeKind::Segmented(select_input(p)),
        "checkbox" => NodeKind::Checkbox(toggle(p)),
        "switch" => NodeKind::Switch(toggle(p)),
        "button" => NodeKind::Button(ButtonBlock {
            label: s(p, "label"),
            look: match p.get("look").and_then(Value::as_str).unwrap_or("default") {
                "primary" => ButtonLook::Primary,
                "ghost" => ButtonLook::Ghost,
                "danger" => ButtonLook::Danger,
                _ => ButtonLook::Default,
            },
            disabled: b(p, "disabled"),
        }),
        "conversation-picker" => NodeKind::ConversationPicker(picker(p)),
        "user-picker" => NodeKind::UserPicker(picker(p)),
        "callout" => NodeKind::Callout(CalloutBlock {
            tone: tone(&p["tone"]),
            title: os(p, "title"),
            text: s(p, "text"),
        }),
        "empty" => NodeKind::Empty(EmptyBlock {
            title: s(p, "title"),
            text: os(p, "text"),
        }),
        k => panic!("unknown kind {k}"),
    }
}

fn look(v: &Value) -> ButtonLook {
    match v.get("look").and_then(Value::as_str).unwrap_or("default") {
        "primary" => ButtonLook::Primary,
        "ghost" => ButtonLook::Ghost,
        "danger" => ButtonLook::Danger,
        _ => ButtonLook::Default,
    }
}

fn header(v: &Value) -> HeaderSpec {
    HeaderSpec {
        badge: v.get("badge").map(|p| BadgeBlock {
            text: s(p, "text"),
            tone: tone(&p["tone"]),
        }),
        subtitle: list(&v["subtitle"])
            .map(|sp| Span {
                text: s(sp, "text"),
                bold: b(sp, "bold"),
                italic: b(sp, "italic"),
                code: b(sp, "code"),
                link: os(sp, "link"),
            })
            .collect(),
        actions: list(&v["actions"])
            .map(|a| HeaderAction {
                id: s(a, "id"),
                label: s(a, "label"),
                icon: os(a, "icon"),
                look: look(a),
                disabled: b(a, "disabled"),
                icon_only: b(a, "icon-only"),
            })
            .collect(),
        menu: list(&v["menu"])
            .map(|m| MenuItem {
                id: s(m, "id"),
                label: s(m, "label"),
                icon: os(m, "icon"),
                danger: b(m, "danger"),
                disabled: b(m, "disabled"),
                note: os(m, "note"),
                separator_before: b(m, "separator-before"),
            })
            .collect(),
        pop_out: os(v, "pop-out"),
    }
}

fn tree(v: &Value) -> ViewTree {
    let nodes = list(&v["nodes"])
        .map(|n| Node {
            id: os(n, "id"),
            parent: n["parent"].as_u64().map(|p| p as u32),
            kind: kind(&n["kind"]),
        })
        .collect();
    ViewTree {
        nodes,
        header: v.get("header").map(header),
    }
}

#[test]
fn shared_view_tree_vectors() {
    let mut files: Vec<_> = std::fs::read_dir(dir())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    files.sort();
    assert!(files.len() >= 20, "vectors missing in {}", dir().display());
    for f in files {
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&f).unwrap()).unwrap();
        let t = tree(&v);
        let got = validate(&t);
        match (v["verdict"].as_str().unwrap(), &got) {
            ("ok", Ok(())) => {
                assert_eq!(
                    measure(&t),
                    v["size"].as_u64().unwrap() as usize,
                    "{name}: size"
                );
            }
            ("invalid", Err(ViewError::Invalid(why))) | ("limit", Err(ViewError::Limit(why))) => {
                let rule = v["rule"].as_u64().unwrap();
                assert!(
                    why.starts_with(&format!("rule {rule}:")),
                    "{name}: wanted rule {rule}, got {why}"
                );
            }
            (want, got) => panic!("{name}: wanted {want}, got {got:?}"),
        }
    }
}

#[test]
fn a_tree_over_256_kb_is_limit() {
    let t = ViewTree {
        nodes: vec![Node {
            id: None,
            parent: None,
            kind: NodeKind::Heading("x".repeat(MAX_BYTES)),
        }],
        header: None,
    };
    assert_eq!(measure(&t), MAX_BYTES + 16);
    let err = validate(&t).unwrap_err();
    assert!(
        matches!(&err, ViewError::Limit(why) if why.starts_with("rule 8:")),
        "{err:?}"
    );
}

fn diff_with_note(body: String) -> ViewTree {
    ViewTree {
        nodes: vec![Node {
            id: None,
            parent: None,
            kind: NodeKind::Diff(DiffBlock {
                split: false,
                title: None,
                viewed: None,
                hunks: vec![DiffHunk {
                    header: "@@".into(),
                    hidden_before: 0,
                    lines: vec![],
                    notes: vec![DiffNote {
                        line: 0,
                        author: "a".into(),
                        body,
                        when: "now".into(),
                    }],
                }],
            }),
        }],
        header: None,
    }
}

#[test]
fn diff_notes_count_toward_size() {
    // 16 node + el(2 header + el(1 + 5 + 3 + 300_000)) hunk, notes included.
    let t = diff_with_note("x".repeat(300_000));
    let err = validate(&t).unwrap_err();
    assert!(
        matches!(&err, ViewError::Limit(why) if why.starts_with("rule 8:")),
        "{err:?}"
    );
    assert_eq!(
        measure(&diff_with_note("x".into())),
        16 + 4 + 2 + 4 + 1 + 1 + 3
    );
}

#[test]
fn a_patch_keeps_the_header() {
    let mut view = ViewTree {
        nodes: vec![
            Node {
                id: Some("r".into()),
                parent: None,
                kind: NodeKind::Column,
            },
            Node {
                id: Some("c".into()),
                parent: Some(0),
                kind: NodeKind::Caption("a".into()),
            },
        ],
        header: Some(HeaderSpec {
            pop_out: Some("pop".into()),
            ..HeaderSpec::default()
        }),
    };
    let patch = ViewTree {
        nodes: vec![Node {
            id: Some("c".into()),
            parent: None,
            kind: NodeKind::Caption("b".into()),
        }],
        header: None,
    };
    apply_patch(&mut view, "c", patch).unwrap();
    assert_eq!(view.header.unwrap().pop_out.as_deref(), Some("pop"));
}
