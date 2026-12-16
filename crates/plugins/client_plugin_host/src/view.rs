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

/// The header of a web page, validated like the header of a tree: a view
/// with one empty column under it goes through the same rules.
pub(crate) fn checked_header(
    header: wit::HeaderSpec,
    grant: &Grant,
) -> Result<pv::HeaderSpec, ViewError> {
    let tree = ViewTree {
        nodes: vec![pv::Node {
            id: None,
            parent: None,
            kind: pv::NodeKind::Column,
        }],
        header: Some(header_from_wit(header)),
    };
    check_tree(&tree, grant)?;
    Ok(tree.header.unwrap_or_default())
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

fn look(l: wit::ButtonLook) -> pv::ButtonLook {
    match l {
        wit::ButtonLook::Primary => pv::ButtonLook::Primary,
        wit::ButtonLook::Default => pv::ButtonLook::Default,
        wit::ButtonLook::Ghost => pv::ButtonLook::Ghost,
        wit::ButtonLook::Danger => pv::ButtonLook::Danger,
    }
}

fn span(s: wit::Span) -> pv::Span {
    pv::Span {
        text: s.text,
        bold: s.bold,
        italic: s.italic,
        code: s.code,
        link: s.link,
    }
}

fn header_from_wit(h: wit::HeaderSpec) -> pv::HeaderSpec {
    pv::HeaderSpec {
        badge: h.badge.map(|b| pv::BadgeBlock {
            text: b.text,
            tone: tone(b.tone),
        }),
        subtitle: h.subtitle.into_iter().map(span).collect(),
        actions: h
            .actions
            .into_iter()
            .map(|a| pv::HeaderAction {
                id: a.id,
                label: a.label,
                icon: a.icon,
                look: look(a.look),
                disabled: a.disabled,
                icon_only: a.icon_only,
            })
            .collect(),
        menu: h
            .menu
            .into_iter()
            .map(|m| pv::MenuItem {
                id: m.id,
                label: m.label,
                icon: m.icon,
                danger: m.danger,
                disabled: m.disabled,
                note: m.note,
                separator_before: m.separator_before,
            })
            .collect(),
        pop_out: h.pop_out,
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
        W::Split(s) => K::Split(pv::SplitBlock {
            side_start: s.side_start,
            resizable: s.resizable,
        }),
        W::Heading(s) => K::Heading(s),
        W::Text(spans) => K::Text(spans.into_iter().map(span).collect()),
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
            title: d.title,
            viewed: d.viewed,
            hunks: d
                .hunks
                .into_iter()
                .map(|h| pv::DiffHunk {
                    header: h.header,
                    hidden_before: h.hidden_before,
                    notes: h
                        .notes
                        .into_iter()
                        .map(|n| pv::DiffNote {
                            line: n.line,
                            author: n.author,
                            body: n.body,
                            when: n.when,
                        })
                        .collect(),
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
        W::Tree(t) => K::Tree(pv::TreeBlock {
            filter: t.filter,
            entries: t
                .entries
                .into_iter()
                .map(|e| pv::TreeEntry {
                    label: e.label,
                    depth: e.depth,
                    expandable: e.expandable,
                    expanded: e.expanded,
                    selected: e.selected,
                    checked: e.checked,
                    note: e.note,
                })
                .collect(),
        }),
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
            look: look(b.look),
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
        header: tree.header.map(header_from_wit),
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
        ViewEvent::Check {
            node,
            index,
            checked,
        } => wit::Event::Check(wit::CheckEvent {
            node: node.clone(),
            index: *index,
            checked: *checked,
        }),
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
            header: None,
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
    fn a_view_source_needs_a_valid_key_and_no_grant() {
        check_tree(&image("view:scene-1"), &Grant::default()).unwrap();
        for src in ["view:", "view:Scene", "view:a/b", "view:a.svg"] {
            let err = check_tree(&image(src), &Grant::default()).unwrap_err();
            assert!(
                matches!(&err, ViewError::Invalid(why) if why.starts_with("rule 10:")),
                "{src}: {err:?}"
            );
        }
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
            header: None,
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

    fn wit_node(id: Option<&str>, parent: Option<u32>, kind: wit::NodeKind) -> wit::Node {
        wit::Node {
            id: id.map(str::to_owned),
            parent,
            kind,
        }
    }

    #[test]
    fn tree_block_roundtrip() {
        let tree = wit::ViewTree {
            nodes: vec![wit_node(
                Some("files"),
                None,
                wit::NodeKind::Tree(wit::TreeBlock {
                    entries: vec![wit::TreeEntry {
                        label: "main.rs".into(),
                        depth: 1,
                        expandable: false,
                        expanded: false,
                        selected: true,
                        checked: Some(true),
                        note: Some("+12 -3".into()),
                    }],
                    filter: Some("Filter".into()),
                }),
            )],
            header: None,
        };
        let tree = tree_from_wit(tree);
        let pv::NodeKind::Tree(block) = &tree.nodes[0].kind else {
            panic!("not a tree");
        };
        assert_eq!(block.filter.as_deref(), Some("Filter"));
        let e = &block.entries[0];
        assert!(e.selected);
        assert_eq!(e.checked, Some(true));
        assert_eq!(e.note.as_deref(), Some("+12 -3"));
        check_tree(&tree, &Grant::default()).unwrap();
    }

    #[test]
    fn split_block_roundtrip() {
        let tree = wit::ViewTree {
            nodes: vec![
                wit_node(
                    Some("pane"),
                    None,
                    wit::NodeKind::Split(wit::SplitBlock {
                        side_start: true,
                        resizable: true,
                    }),
                ),
                wit_node(None, Some(0), wit::NodeKind::Card),
                wit_node(None, Some(0), wit::NodeKind::Card),
            ],
            header: None,
        };
        let tree = tree_from_wit(tree);
        assert_eq!(
            tree.nodes[0].kind,
            pv::NodeKind::Split(pv::SplitBlock {
                side_start: true,
                resizable: true
            })
        );
        check_tree(&tree, &Grant::default()).unwrap();
    }

    #[test]
    fn diff_and_header_roundtrip() {
        let tree = wit::ViewTree {
            nodes: vec![wit_node(
                Some("d"),
                None,
                wit::NodeKind::Diff(wit::DiffBlock {
                    split: true,
                    title: Some("a.rs".into()),
                    viewed: Some(false),
                    hunks: vec![wit::DiffHunk {
                        header: "@@".into(),
                        lines: vec![wit::DiffLine {
                            kind: wit::DiffLineKind::Added,
                            text: "x".into(),
                        }],
                        notes: vec![wit::DiffNote {
                            line: 0,
                            author: "ada".into(),
                            body: "nit".into(),
                            when: "1h".into(),
                        }],
                        hidden_before: 4,
                    }],
                }),
            )],
            header: Some(wit::HeaderSpec {
                badge: Some(wit::BadgeBlock {
                    text: "Open".into(),
                    tone: wit::Tone::Success,
                }),
                subtitle: vec![wit::Span {
                    text: "main".into(),
                    bold: false,
                    italic: false,
                    code: true,
                    link: None,
                }],
                actions: vec![wit::HeaderAction {
                    id: "approve".into(),
                    label: "Approve".into(),
                    icon: Some("check".into()),
                    look: wit::ButtonLook::Primary,
                    disabled: false,
                    icon_only: true,
                }],
                menu: vec![wit::MenuItem {
                    id: "close".into(),
                    label: "Close".into(),
                    icon: None,
                    danger: true,
                    disabled: true,
                    note: Some("Not now".into()),
                    separator_before: true,
                }],
                pop_out: Some("pop".into()),
            }),
        };
        let tree = tree_from_wit(tree);
        let pv::NodeKind::Diff(d) = &tree.nodes[0].kind else {
            panic!("not a diff");
        };
        assert_eq!(d.title.as_deref(), Some("a.rs"));
        assert_eq!(d.viewed, Some(false));
        assert_eq!(d.hunks[0].hidden_before, 4);
        assert_eq!(d.hunks[0].notes[0].body, "nit");
        let h = tree.header.as_ref().unwrap();
        assert_eq!(h.badge.as_ref().unwrap().tone, pv::Tone::Success);
        assert!(h.subtitle[0].code);
        assert!(h.actions[0].icon_only);
        assert_eq!(h.actions[0].look, pv::ButtonLook::Primary);
        assert!(h.menu[0].danger && h.menu[0].disabled && h.menu[0].separator_before);
        assert_eq!(h.pop_out.as_deref(), Some("pop"));
        check_tree(&tree, &Grant::default()).unwrap();
    }

    #[test]
    fn a_check_event_keeps_its_payload() {
        let event = ViewEvent::Check {
            node: "files".into(),
            index: 3,
            checked: true,
        };
        let wit::Event::Check(c) = event_to_wit(&event) else {
            panic!("not a check");
        };
        assert_eq!((c.node.as_str(), c.index, c.checked), ("files", 3, true));
    }
}
