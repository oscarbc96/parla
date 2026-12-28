use std::sync::Arc;

use domain::rich_view::{Node, Role, SpanCx, block_node, text_node};
use domain::test_support::{member, uid};
use domain::{
    Block, Chart, ChartKind, ChartSeries, Column, ColumnAlign, Columns, GridLines, Inline,
    RichText, Style, Tile, UserGroup, WorkspaceState,
};
use jiff::tz::TimeZone;
use settings::{Clock, WorkspaceKey};

fn state() -> WorkspaceState {
    let mut state = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 1000);
    state.self_user = Some(uid("u1"));
    state.members.insert(uid("u1"), member("u1", "Alice"));
    state.members.insert(uid("u2"), member("u2", "Bob"));
    state
}

fn with_cx<R>(state: &WorkspaceState, f: impl FnOnce(&SpanCx) -> R) -> R {
    let l = i18n::Localizer::new(vec!["en".parse().unwrap()], &[]).unwrap();
    f(&SpanCx {
        source: state,
        localizer: &l,
        tz: &TimeZone::UTC,
        clock: Clock::H24,
        custom_emoji_images: false,
    })
}

fn text(s: &str) -> Inline {
    Inline::Text {
        text: s.into(),
        style: Style::default(),
    }
}

fn nodes(state: &WorkspaceState, items: Vec<Inline>) -> domain::rich_view::TextNode {
    with_cx(state, |cx| text_node(&items, cx))
}

#[test]
fn group_mentions_show_the_handle_and_highlight_my_groups() {
    let mut s = state();
    for (id, handle, mine) in [("S1", "eng", true), ("S2", "design", false)] {
        s.user_groups.insert(
            id.into(),
            UserGroup {
                id: id.into(),
                handle: handle.into(),
                name: handle.into(),
                member_count: 3,
                is_member: mine,
                description: "".into(),
            },
        );
    }
    let g = |id: &str, label: Option<&str>| Inline::Group {
        id: id.into(),
        label: label.map(Into::into),
    };
    let t = nodes(
        &s,
        vec![
            g("S1", None),
            text(" "),
            g("S2", Some("@old-name")),
            text(" "),
            g("S9", Some("ops")),
        ],
    );
    assert_eq!(t.text, "@eng @design @ops");
    let roles: Vec<_> = t.spans.iter().filter_map(|s| s.role.clone()).collect();
    let mention = |me, id: &str| Role::Group { me, id: id.into() };
    assert_eq!(
        roles,
        [
            mention(true, "S1"),
            mention(false, "S2"),
            mention(false, "S9")
        ]
    );
}

#[test]
fn self_mention_is_marked_and_carries_its_target() {
    let t = nodes(
        &state(),
        vec![
            text("hi "),
            Inline::User {
                id: uid("u1"),
                label: None,
            },
            text(" and "),
            Inline::User {
                id: uid("u2"),
                label: None,
            },
        ],
    );
    assert_eq!(t.text, "hi @Alice and @Bob");
    let roles: Vec<_> = t.spans.iter().filter_map(|s| s.role.clone()).collect();
    assert_eq!(
        roles,
        [
            Role::Mention {
                me: true,
                user: Some(uid("u1"))
            },
            Role::Mention {
                me: false,
                user: Some(uid("u2"))
            }
        ]
    );
}

#[test]
fn unknown_member_falls_back_to_label() {
    let t = nodes(
        &state(),
        vec![
            Inline::User {
                id: uid("u9"),
                label: Some("carol".into()),
            },
            text(" "),
            Inline::User {
                id: uid("u8"),
                label: None,
            },
        ],
    );
    assert_eq!(t.text, "@carol @Unknown");
}

#[test]
fn handle_only_member_mention_shows_the_handle() {
    let mut s = state();
    let mut h = member("u7", "");
    h.display_name = "".into();
    h.real_name = "".into();
    h.handle = "dana".into();
    s.members.insert(uid("u7"), h);
    let t = nodes(
        &s,
        vec![Inline::User {
            id: uid("u7"),
            label: None,
        }],
    );
    assert_eq!(t.text, "@dana");
}

#[test]
fn inline_code_has_a_padded_chip() {
    let t = nodes(
        &state(),
        vec![text("before "), Inline::Code("x".into()), text(" after")],
    );
    let span = t
        .spans
        .iter()
        .find(|s| s.role == Some(Role::Code))
        .expect("code span");
    let covered = &t.text[span.range.clone()];
    assert!(covered.starts_with('\u{2009}') && covered.ends_with('\u{2009}'));
    assert_eq!(covered.replace('\u{2009}', ""), "x");
}

#[test]
fn runs_cover_the_text_without_byte_ranges() {
    let t = nodes(
        &state(),
        vec![
            text("hi "),
            Inline::User {
                id: uid("u2"),
                label: None,
            },
            text("!"),
        ],
    );
    let runs: Vec<_> = t
        .runs()
        .into_iter()
        .map(|(s, _, r)| (s, r.cloned()))
        .collect();
    assert_eq!(
        runs,
        [
            ("hi ", None),
            (
                "@Bob",
                Some(Role::Mention {
                    me: false,
                    user: Some(uid("u2"))
                })
            ),
            ("!", None),
        ]
    );
}

#[test]
fn card_fields_are_a_grid_of_labels_over_values() {
    let s = state();
    let card = Block::Card(domain::Card {
        color: None,
        author: None,
        title: None,
        body: vec![],
        fields: vec![(Arc::from("Channel"), vec![text("beta to stable")])],
        image: None,
        thumb: None,
        footer: None,
    });
    match with_cx(&s, |cx| block_node(&card, cx)) {
        Node::Card { children, .. } => match &children[0] {
            Node::Fields(fields) => {
                assert_eq!(fields[0].0.text, "Channel");
                assert_eq!(fields[0].1.text, "beta to stable");
            }
            n => panic!("not fields: {n:?}"),
        },
        n => panic!("not a card: {n:?}"),
    }
}

#[test]
fn a_code_block_keeps_its_raw_text_and_language() {
    let s = state();
    let b = Block::Code {
        lang: Some(Arc::from("rust")),
        text: Arc::from("let x = 1;"),
    };
    match with_cx(&s, |cx| block_node(&b, cx)) {
        Node::Code { lang, text } => {
            assert_eq!(lang.as_deref(), Some("rust"));
            assert_eq!(&*text, "let x = 1;");
        }
        n => panic!("not code: {n:?}"),
    }
}

fn report() -> Vec<Block> {
    let para = |s: &str| Block::Paragraph(vec![text(s)]);
    vec![
        Block::Columns(Columns {
            label: Some("Trend".into()),
            lines: GridLines::Rows,
            rows: vec![vec![
                Column {
                    share: 3,
                    align: ColumnAlign::Start,
                    blocks: vec![Block::Chart(
                        Chart {
                            title: "Open".into(),
                            kind: ChartKind::Bar,
                            categories: vec!["W1".into()],
                            series: vec![ChartSeries {
                                name: "n".into(),
                                values: vec![Some(4.0)],
                            }],
                            x_label: None,
                            y_label: None,
                        }
                        .into(),
                    )],
                },
                Column {
                    share: 1,
                    align: ColumnAlign::End,
                    blocks: vec![para("side")],
                },
            ]],
        }),
        Block::Tiles(vec![Tile {
            picture: None,
            title: vec![text("item")],
            subtitle: vec![text("late")],
            body: vec![para("why")],
        }]),
    ]
}

#[test]
fn columns_keep_shares_and_tiles_are_title_subtitle_and_body() {
    let s = state();
    let got: Vec<Node> = with_cx(&s, |cx| {
        report().iter().map(|b| block_node(b, cx)).collect()
    });
    let Node::Columns { label, lines, rows } = &got[0] else {
        panic!("{:?}", got[0])
    };
    assert_eq!(label.as_ref().unwrap().text, "Trend");
    assert_eq!(*lines, GridLines::Rows);
    assert_eq!((rows[0][0].share, rows[0][1].align), (3, ColumnAlign::End));
    assert!(matches!(&rows[0][0].children[..], [Node::Chart(_)]));
    let Node::Tiles(tiles) = &got[1] else {
        panic!("{:?}", got[1])
    };
    assert!(matches!(
        &tiles[0][..],
        [Node::CardTitle(_), Node::Context(_), Node::Text(_)]
    ));
}

#[test]
fn plain_text_has_the_chart_data_and_the_tiles() {
    let t = RichText {
        blocks: report().into(),
    }
    .plain_text();
    assert_eq!(t, "Trend\nOpen\n\tn\nW1\t4\nside\nitem\nlate\nwhy");
}
