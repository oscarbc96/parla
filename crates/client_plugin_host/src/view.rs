//! View trees at the host boundary: the WIT types a guest hands over become
//! the plain [`client_plugin_view`] types the app draws, and view events and the
//! invocation context go the other way. [`check_tree`] is the one check
//! every tree passes before the app sees it: rules 1 to 10 of
//! `parla_client_plugin_api/wit/view.wit`, rule 10 with the plugin's grant.

use client_plugin_view as pv;
use client_plugin_view::{ViewError, ViewEvent, ViewTree};

use crate::api::parla::client_plugin::{types as wit_types, view as wit};
use crate::backend::ApiError;
use crate::caps::{Grant, granted_https};

/// One message: its conversation and its id there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageRef {
    pub conversation: String,
    pub message: String,
}

/// Where the plugin was invoked: ids only (the WIT `context`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InvokeContext {
    pub workspace: Option<String>,
    pub conversation: Option<String>,
    pub thread: Option<String>,
    pub message: Option<MessageRef>,
}

/// Validates `tree` (rules 1 to 10, in order) for a plugin with `grant`:
/// an `https://` image must be on a host of the grant's `network`; bundled
/// `assets/` paths need no grant. An avatar `url` has no bundled form, so it
/// is always an https URL on a granted host.
pub fn check_tree(tree: &ViewTree, grant: &Grant) -> Result<(), ViewError> {
    pv::validate(tree)?;
    for (i, node) in tree.nodes.iter().enumerate() {
        let (what, granted) = match &node.kind {
            pv::NodeKind::Image(image) => (
                "image",
                !image.src.starts_with("https://") || granted_https(grant, &image.src),
            ),
            pv::NodeKind::Avatar(avatar) => (
                "avatar",
                avatar
                    .url
                    .as_deref()
                    .is_none_or(|url| granted_https(grant, url)),
            ),
            _ => continue,
        };
        if !granted {
            return Err(ViewError::Invalid(format!(
                "rule 10: node {i} {what} is not on a host the plugin may reach"
            )));
        }
    }
    Ok(())
}

/// A broken tree as the host call error the guest sees.
pub(crate) fn api_error(e: ViewError) -> ApiError {
    match e {
        ViewError::Invalid(why) => ApiError::Invalid(why),
        ViewError::Limit(why) => ApiError::Limit(why),
    }
}

/// A guest's tree as plain data, converted and checked for `grant`.
pub(crate) fn checked_tree(tree: wit::ViewTree, grant: &Grant) -> Result<ViewTree, ViewError> {
    let tree = tree_from_wit(tree);
    check_tree(&tree, grant)?;
    Ok(tree)
}

fn tone(t: wit::Tone) -> pv::Tone {
    match t {
        wit::Tone::Accent => pv::Tone::Accent,
        wit::Tone::Success => pv::Tone::Success,
        wit::Tone::Warning => pv::Tone::Warning,
        wit::Tone::Danger => pv::Tone::Danger,
        wit::Tone::Info => pv::Tone::Info,
        wit::Tone::Muted => pv::Tone::Muted,
    }
}

fn text_input(t: wit::TextInput) -> pv::TextInput {
    pv::TextInput {
        label: t.label,
        value: t.value,
        placeholder: t.placeholder,
    }
}

fn select_input(s: wit::SelectInput) -> pv::SelectInput {
    pv::SelectInput {
        label: s.label,
        options: s
            .options
            .into_iter()
            .map(|c| pv::Choice {
                value: c.value,
                label: c.label,
            })
            .collect(),
        value: s.value,
    }
}

fn toggle(t: wit::ToggleInput) -> pv::ToggleInput {
    pv::ToggleInput {
        label: t.label,
        checked: t.checked,
    }
}

fn kind_from_wit(kind: wit::NodeKind) -> pv::NodeKind {
    use pv::NodeKind as K;
    use wit::NodeKind as W;
    match kind {
        W::Column => K::Column,
        W::Row => K::Row,
        W::Grid(columns) => K::Grid(columns),
        W::Card => K::Card,
        W::Divider => K::Divider,
        W::Spacer => K::Spacer,
        W::Tabs(labels) => K::Tabs(labels),
        W::Split => K::Split,
        W::Heading(s) => K::Heading(s),
        W::Text(spans) => K::Text(
            spans
                .into_iter()
                .map(|s| pv::Span {
                    text: s.text,
                    bold: s.bold,
                    italic: s.italic,
                    code: s.code,
                    link: s.link,
                })
                .collect(),
        ),
        W::Label(s) => K::Label(s),
        W::Caption(s) => K::Caption(s),
        W::Code(c) => K::Code(pv::CodeBlock {
            text: c.text,
            language: c.language,
            line_numbers: c.line_numbers,
            highlight: c.highlight,
        }),
        W::Diff(d) => K::Diff(pv::DiffBlock {
            split: d.split,
            hunks: d
                .hunks
                .into_iter()
                .map(|h| pv::DiffHunk {
                    header: h.header,
                    lines: h
                        .lines
                        .into_iter()
                        .map(|l| pv::DiffLine {
                            kind: match l.kind {
                                wit::DiffLineKind::Context => pv::DiffLineKind::Context,
                                wit::DiffLineKind::Added => pv::DiffLineKind::Added,
                                wit::DiffLineKind::Removed => pv::DiffLineKind::Removed,
                            },
                            text: l.text,
                        })
                        .collect(),
                })
                .collect(),
        }),
        W::Table(t) => K::Table(pv::TableBlock {
            columns: t.columns,
            rows: t.rows,
            selectable: t.selectable,
            load_more: t.load_more,
        }),
        W::List(l) => K::List(pv::ListBlock {
            selectable: l.selectable,
            load_more: l.load_more,
        }),
        W::Tree(entries) => K::Tree(
            entries
                .into_iter()
                .map(|e| pv::TreeEntry {
                    label: e.label,
                    depth: e.depth,
                    expandable: e.expandable,
                    expanded: e.expanded,
                })
                .collect(),
        ),
        W::Stat(s) => K::Stat(pv::StatBlock {
            label: s.label,
            value: s.value,
            note: s.note,
        }),
        W::Progress(p) => K::Progress(pv::ProgressBlock {
            value: p.value,
            label: p.label,
        }),
        W::Badge(b) => K::Badge(pv::BadgeBlock {
            text: b.text,
            tone: tone(b.tone),
        }),
        W::Chip(s) => K::Chip(s),
        W::Avatar(a) => K::Avatar(pv::AvatarBlock {
            name: a.name,
            url: a.url,
        }),
        W::Image(i) => K::Image(pv::ImageBlock {
            src: i.src,
            alt: i.alt,
            width: i.width,
            height: i.height,
        }),
        W::Icon(i) => K::Icon(pv::IconBlock {
            name: i.name,
            label: i.label,
            tone: i.tone.map(tone),
        }),
        W::Input(t) => K::Input(text_input(t)),
        W::Textarea(t) => K::Textarea(text_input(t)),
        W::Select(s) => K::Select(select_input(s)),
        W::Checkbox(t) => K::Checkbox(toggle(t)),
        W::Switch(t) => K::Switch(toggle(t)),
        W::Segmented(s) => K::Segmented(select_input(s)),
        W::Button(b) => K::Button(pv::ButtonBlock {
            label: b.label,
            look: match b.look {
                wit::ButtonLook::Primary => pv::ButtonLook::Primary,
                wit::ButtonLook::Default => pv::ButtonLook::Default,
                wit::ButtonLook::Ghost => pv::ButtonLook::Ghost,
                wit::ButtonLook::Danger => pv::ButtonLook::Danger,
            },
            disabled: b.disabled,
        }),
        W::Form => K::Form,
        W::ConversationPicker(p) => K::ConversationPicker(pv::Picker { label: p.label }),
        W::UserPicker(p) => K::UserPicker(pv::Picker { label: p.label }),
        W::Callout(c) => K::Callout(pv::CalloutBlock {
            tone: tone(c.tone),
            title: c.title,
            text: c.text,
        }),
        W::Empty(e) => K::Empty(pv::EmptyBlock {
            title: e.title,
            text: e.text,
        }),
        W::Spinner => K::Spinner,
        W::Skeleton => K::Skeleton,
    }
}

/// A guest's tree as plain data; nothing is checked here.
pub(crate) fn tree_from_wit(tree: wit::ViewTree) -> ViewTree {
    ViewTree {
        nodes: tree
            .nodes
            .into_iter()
            .map(|n| pv::Node {
                id: n.id,
                parent: n.parent,
                kind: kind_from_wit(n.kind),
            })
            .collect(),
    }
}

fn field_value(value: &pv::FieldValue) -> wit::FieldValue {
    match value {
        pv::FieldValue::Text(s) => wit::FieldValue::Text(s.clone()),
        pv::FieldValue::Toggle(b) => wit::FieldValue::Toggle(*b),
        pv::FieldValue::Choice(s) => wit::FieldValue::Choice(s.clone()),
        pv::FieldValue::Conversation(t) => {
            wit::FieldValue::Conversation(wit_types::ConversationTarget {
                workspace: t.workspace.clone(),
                conversation: t.id.clone(),
            })
        }
        pv::FieldValue::User(t) => wit::FieldValue::User(wit_types::UserTarget {
            workspace: t.workspace.clone(),
            user: t.id.clone(),
        }),
    }
}

fn index_event(node: &str, index: u32) -> wit::IndexEvent {
    wit::IndexEvent {
        node: node.to_owned(),
        index,
    }
}

/// A view event as the guest's `views` export takes it.
pub(crate) fn event_to_wit(event: &ViewEvent) -> wit::Event {
    match event {
        ViewEvent::Click(node) => wit::Event::Click(node.clone()),
        ViewEvent::Change { node, value } => wit::Event::Change(wit::ChangeEvent {
            node: node.clone(),
            value: field_value(value),
        }),
        ViewEvent::Submit { form, values } => wit::Event::Submit(wit::SubmitEvent {
            form: form.clone(),
            values: values
                .iter()
                .map(|(node, value)| (node.clone(), field_value(value)))
                .collect(),
        }),
        ViewEvent::Select { node, index } => wit::Event::Select(index_event(node, *index)),
        ViewEvent::Tab { node, index } => wit::Event::Tab(index_event(node, *index)),
        ViewEvent::Expand { node, index } => wit::Event::Expand(index_event(node, *index)),
        ViewEvent::LoadMore(node) => wit::Event::LoadMore(node.clone()),
        ViewEvent::Refresh => wit::Event::Refresh,
        ViewEvent::Closed => wit::Event::Closed,
        ViewEvent::PoppedOut => wit::Event::PoppedOut,
    }
}

pub(crate) fn message_ref_to_wit(message: &MessageRef) -> wit_types::MessageRef {
    wit_types::MessageRef {
        conversation: message.conversation.clone(),
        message: message.message.clone(),
    }
}

pub(crate) fn context_to_wit(context: &InvokeContext) -> wit_types::Context {
    wit_types::Context {
        workspace: context.workspace.clone(),
        conversation: context.conversation.clone(),
        thread: context.thread.clone(),
        message: context.message.as_ref().map(message_ref_to_wit),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::NetworkHost;

    fn image(src: &str) -> ViewTree {
        ViewTree {
            nodes: vec![pv::Node {
                id: None,
                parent: None,
                kind: pv::NodeKind::Image(pv::ImageBlock {
                    src: src.to_owned(),
                    alt: "A".to_owned(),
                    width: None,
                    height: None,
                }),
            }],
        }
    }

    fn grant(hosts: &[&str]) -> Grant {
        let mut grant = Grant::default();
        for h in hosts {
            grant.network.insert(NetworkHost::parse(h).unwrap());
        }
        grant
    }

    #[test]
    fn an_image_needs_a_granted_host() {
        let g = grant(&["img.example.test"]);
        check_tree(&image("https://img.example.test/a.png"), &g).unwrap();
        check_tree(&image("assets/logo.png"), &g).unwrap();
        check_tree(&image("assets/logo.png"), &Grant::default()).unwrap();
        for src in [
            "https://evil.example.test/a.png",
            "https://img.example.test:8443/a.png",
            "https://user@img.example.test/a.png",
            "https://:pw@img.example.test/a.png",
            "https://127.0.0.1/a.png",
            "http://img.example.test/a.png",
            "assets/../secret.png",
        ] {
            let err = check_tree(&image(src), &g).unwrap_err();
            assert!(
                matches!(&err, ViewError::Invalid(why) if why.starts_with("rule 10:")),
                "{src}: {err:?}"
            );
            // The text never repeats the URL.
            assert!(!err.message().contains("example.test"), "{err:?}");
        }
    }

    fn avatar(url: Option<&str>) -> ViewTree {
        ViewTree {
            nodes: vec![pv::Node {
                id: None,
                parent: None,
                kind: pv::NodeKind::Avatar(pv::AvatarBlock {
                    name: "Ada".to_owned(),
                    url: url.map(str::to_owned),
                }),
            }],
        }
    }

    #[test]
    fn an_avatar_url_needs_a_granted_host() {
        let g = grant(&["img.example.test"]);
        check_tree(&avatar(None), &g).unwrap();
        check_tree(&avatar(Some("https://img.example.test/a.png")), &g).unwrap();
        for url in [
            "https://evil.example.test/a.png",
            "https://img.example.test:8443/a.png",
            "https://:pw@img.example.test/a.png",
            "http://img.example.test/a.png",
            "assets/a.png",
        ] {
            let err = check_tree(&avatar(Some(url)), &g).unwrap_err();
            assert!(
                matches!(&err, ViewError::Invalid(why) if why.starts_with("rule 10:")),
                "{url}: {err:?}"
            );
            assert!(!err.message().contains("example.test"), "{err:?}");
        }
    }

    #[test]
    fn earlier_rules_come_before_the_grant_check() {
        let mut tree = image("https://evil.example.test/a.png");
        tree.nodes.push(pv::Node {
            id: None,
            parent: Some(0),
            kind: pv::NodeKind::Divider,
        });
        let err = check_tree(&tree, &Grant::default()).unwrap_err();
        assert!(
            matches!(&err, ViewError::Invalid(why) if why.starts_with("rule 5:")),
            "{err:?}"
        );
    }

    #[test]
    fn events_keep_their_payload() {
        let event = ViewEvent::Submit {
            form: "f".into(),
            values: vec![
                ("a".into(), pv::FieldValue::Toggle(true)),
                (
                    "b".into(),
                    pv::FieldValue::User(pv::Target {
                        workspace: "w".into(),
                        id: "u".into(),
                    }),
                ),
            ],
        };
        let wit::Event::Submit(submit) = event_to_wit(&event) else {
            panic!("not a submit");
        };
        assert_eq!(submit.form, "f");
        assert!(matches!(
            &submit.values[0],
            (node, wit::FieldValue::Toggle(true)) if node == "a"
        ));
        assert!(matches!(
            &submit.values[1],
            (_, wit::FieldValue::User(t)) if t.workspace == "w" && t.user == "u"
        ));
    }
}
