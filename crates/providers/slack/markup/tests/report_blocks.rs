//! The blocks of a bot's report: columns, charts, cards and data tables.

use domain::{Block, ChartKind, ColumnAlign, GridLines, Inline, Style};
use serde_json::value::RawValue;
use slack_markup::parse_blocks;

fn parse(s: &str) -> Vec<Block> {
    parse_blocks(&RawValue::from_string(s.to_string()).unwrap())
}

fn report() -> Vec<Block> {
    parse(include_str!("fixtures/blocks/report.json"))
}

fn text(s: &str) -> Inline {
    Inline::Text {
        text: s.into(),
        style: Style::default(),
    }
}

fn bold(s: &str) -> Inline {
    Inline::Text {
        text: s.into(),
        style: Style {
            bold: true,
            ..Default::default()
        },
    }
}

fn chart_json(chart: &str) -> String {
    format!(r#"[{{"type":"data_visualization","title":"T","chart":{chart}}}]"#)
}

#[test]
fn every_block_of_the_report_is_supported() {
    let blocks = report();
    assert_eq!(blocks.len(), 7, "{blocks:#?}");
    assert!(
        !blocks
            .iter()
            .any(|b| matches!(b, Block::Unsupported { .. }))
    );
}

#[test]
fn a_layout_is_columns_with_shares_and_alignment() {
    let blocks = report();
    let Block::Columns(c) = &blocks[1] else {
        panic!("{:?}", blocks[1])
    };
    assert_eq!(c.label, None, "the label is not visible");
    assert_eq!(c.lines, GridLines::None);
    let [row] = c.rows.as_slice() else {
        panic!("{:?}", c.rows)
    };
    let shares: Vec<_> = row.iter().map(|c| (c.share, c.align)).collect();
    assert_eq!(shares, [(3, ColumnAlign::Start), (1, ColumnAlign::End)]);
    assert!(matches!(&row[0].blocks[..], [Block::Chart(_)]));
    assert!(matches!(&row[1].blocks[..], [Block::Section { .. }]));
}

#[test]
fn a_visible_layout_label_and_its_lines_are_kept() {
    let b = parse(
        r#"[{"type":"layout","label":"Trend","is_label_visible":true,"grid_lines":"outer",
            "rows":[{"items":[{"block":{"type":"divider"}}]}]}]"#,
    );
    let Block::Columns(c) = &b[0] else {
        panic!("{b:?}")
    };
    assert_eq!(c.label.as_deref(), Some("Trend"));
    assert_eq!(c.lines, GridLines::Outer);
    assert_eq!(c.rows[0][0].share, 2, "standard is the default");
}

#[test]
fn a_layout_without_rows_shows_its_fallback_blocks() {
    let b = parse(
        r#"[{"type":"layout","label":"x","rows":[],
            "fallback":[{"type":"section","text":{"type":"plain_text","text":"plain"}}]}]"#,
    );
    assert!(matches!(&b[..], [Block::Section { .. }]), "{b:?}");
}

#[test]
fn a_line_chart_keeps_its_series_axes_and_gaps() {
    let blocks = report();
    let Block::Columns(c) = &blocks[1] else {
        panic!()
    };
    let Block::Chart(chart) = &c.rows[0][0].blocks[0] else {
        panic!()
    };
    assert_eq!(chart.kind, ChartKind::Line);
    assert_eq!(&*chart.title, "Library activity");
    assert_eq!(chart.x_label.as_deref(), Some("Week"));
    assert_eq!(chart.y_label.as_deref(), Some("Count"));
    assert_eq!(chart.categories.len(), 4);
    assert_eq!(&*chart.series[0].name, "Visitors");
    assert_eq!(
        chart.series[0].values,
        [Some(9.0), Some(6.25), Some(11.0), Some(5.0)]
    );
    assert_eq!(&*chart.series[1].name, "Returns");
    // A label a series does not have is a gap, not a zero.
    assert_eq!(
        chart.series[1].values,
        [Some(3.0), Some(8.0), None, Some(6.0)]
    );
}

#[test]
fn categories_come_from_the_data_when_the_axis_has_none() {
    let b = parse(&chart_json(
        r#"{"type":"bar","series":[
            {"name":"a","data":[{"label":"x","value":1}]},
            {"name":"b","data":[{"label":"x","value":-2},{"label":"y","value":3}]}]}"#,
    ));
    let Block::Chart(c) = &b[0] else {
        panic!("{b:?}")
    };
    assert_eq!(c.kind, ChartKind::Bar);
    assert_eq!(c.categories, ["x".into(), "y".into()]);
    assert_eq!(c.series[0].values, [Some(1.0), None]);
    assert_eq!(c.series[1].values, [Some(-2.0), Some(3.0)]);
}

#[test]
fn a_pie_is_one_series_over_its_segments() {
    let b = parse(&chart_json(
        r#"{"type":"pie","segments":[{"label":"x","value":1},{"label":"y","value":3}]}"#,
    ));
    let Block::Chart(c) = &b[0] else {
        panic!("{b:?}")
    };
    assert_eq!(c.kind, ChartKind::Pie);
    assert_eq!(c.categories, ["x".into(), "y".into()]);
    assert_eq!(c.series.len(), 1);
    assert_eq!(c.series[0].values, [Some(1.0), Some(3.0)]);
}

#[test]
fn a_chart_of_an_unknown_type_or_without_data_is_unsupported_with_its_title() {
    for chart in [
        r#"{"type":"radar","series":[{"name":"a","data":[{"label":"x","value":1}]}]}"#,
        r#"{"type":"line","series":[]}"#,
        r#"{"type":"pie"}"#,
    ] {
        let b = parse(&chart_json(chart));
        assert!(
            matches!(&b[..], [Block::Unsupported { fallback }] if &**fallback == "T"),
            "{b:?}"
        );
    }
}

#[test]
fn a_carousel_is_tiles_with_text_and_controls() {
    let blocks = report();
    let Block::Tiles(tiles) = &blocks[4] else {
        panic!("{:?}", blocks[4])
    };
    assert_eq!(tiles.len(), 2);
    assert_eq!(tiles[0].title, [bold("Reading circle")]);
    assert_eq!(tiles[0].subtitle, [text("Friday, 6 places left")]);
    let [Block::Actions(c)] = &tiles[0].body[..] else {
        panic!("{:?}", tiles[0].body)
    };
    assert_eq!(&*c[0].label, "Details");
    assert_eq!(&*c[0].action.as_ref().unwrap().block_id, "b9");
    assert!(
        matches!(&tiles[1].body[..], [Block::Paragraph(p), Block::Context(_)] if p[..] == [text("Chosen by the librarians")])
    );
}

#[test]
fn a_card_alone_is_one_tile_with_its_picture_first() {
    let b = parse(
        r#"[{"type":"card","title":{"type":"plain_text","text":"T"},
            "hero_image":{"type":"image","image_url":"https://i.example.test/a.png","alt_text":"alt"}}]"#,
    );
    let Block::Tiles(t) = &b[0] else {
        panic!("{b:?}")
    };
    assert_eq!(t.len(), 1);
    assert!(matches!(&t[0].picture, Some(p) if &*p.alt == "alt"));
}

#[test]
fn a_data_table_has_a_caption_a_header_and_numbers() {
    let blocks = report();
    assert_eq!(blocks[5], Block::Paragraph(vec![bold("Branches")]));
    let Block::Table { header, rows } = &blocks[6] else {
        panic!("{:?}", blocks[6])
    };
    assert!(header, "the first row of a data table is its header");
    assert_eq!(rows.len(), 3);
    assert!(
        matches!(&rows[1][0][..], [Inline::Link { url, .. }] if &**url == "https://example.test/b/north")
    );
    assert_eq!(rows[1][1], [text("8")]);
    assert_eq!(rows[2][1], [text("6.25")], "a number without its text");
}

#[test]
fn an_unknown_rich_text_element_is_not_dropped() {
    let b = parse(
        r#"[{"type":"rich_text","elements":[{"type":"rich_text_mystery","elements":[{"type":"text","text":"hi"}]}]}]"#,
    );
    assert!(
        matches!(&b[..], [Block::Unsupported { fallback }] if &**fallback == "hi"),
        "{b:?}"
    );
}

const MYSTERY: &str = r#"{"type":"rich_text","elements":[{"type":"rich_text_mystery"}]}"#;

fn message(blocks: &str) -> String {
    slack_markup::parse_message(
        "Report ready",
        Some(&RawValue::from_string(blocks.to_string()).unwrap()),
        None,
        None,
    )
    .plain_text()
}

#[test]
fn the_text_stays_when_no_block_inside_a_wrapper_renders() {
    for blocks in [
        r#"[{"type":"layout","rows":[{"items":[{"block":{"type":"mystery"}}]}]}]"#,
        r#"[{"type":"carousel","elements":[]}]"#,
        r#"[{"type":"card"}]"#,
        r#"[{"type":"data_table","rows":[]}]"#,
    ] {
        assert!(message(blocks).contains("Report ready"), "{blocks}");
    }
    let shown = r#"[{"type":"card","title":{"type":"plain_text","text":"Hi"}}]"#;
    assert!(!message(shown).contains("Report ready"));
}

#[test]
fn an_empty_card_list_or_table_is_an_unsupported_block() {
    for blocks in [
        r#"[{"type":"carousel","elements":[]}]"#,
        r#"[{"type":"card"}]"#,
        r#"[{"type":"data_table","caption":"Load","rows":[]}]"#,
    ] {
        let b = parse(blocks);
        assert!(matches!(&b[..], [Block::Unsupported { .. }]), "{b:?}");
    }
}

#[test]
fn a_layout_parla_cannot_show_uses_its_fallback() {
    let b = parse(
        r#"[{"type":"layout","rows":[{"items":[{"block":{"type":"mystery"}}]}],
            "fallback":[{"type":"section","text":{"type":"plain_text","text":"Plain"}}]}]"#,
    );
    assert!(matches!(&b[..], [Block::Section { .. }]), "{b:?}");
}

#[test]
fn a_column_without_a_block_is_unsupported() {
    let b = parse(r#"[{"type":"layout","rows":[{"items":[{"block":{"type":"divider"}},{}]}]}]"#);
    let Block::Columns(c) = &b[0] else {
        panic!("{b:?}")
    };
    assert!(matches!(
        &c.rows[0][1].blocks[..],
        [Block::Unsupported { .. }]
    ));
}

#[test]
fn an_attachment_keeps_its_text_beside_an_unknown_element() {
    for a in [
        format!(r#"[{{"is_share":true,"text":"hello","blocks":[{MYSTERY}]}}]"#),
        format!(r#"[{{"fallback":"hello","blocks":[{MYSTERY}]}}]"#),
    ] {
        let blocks = slack_markup::parse_attachments(&RawValue::from_string(a.clone()).unwrap());
        let text = domain::RichText {
            blocks: blocks.into(),
        }
        .plain_text();
        assert!(text.contains("hello"), "{a}");
    }
}

#[test]
fn a_cell_keeps_the_text_of_an_unknown_element() {
    let b = parse(
        r#"[{"type":"table","rows":[[{"type":"rich_text","elements":[
            {"type":"rich_text_mystery","elements":[{"type":"text","text":"hi"}]}]}]]}]"#,
    );
    let Block::Table { rows, .. } = &b[0] else {
        panic!("{b:?}")
    };
    assert_eq!(rows[0][0], [text("hi")]);
}

#[test]
fn categories_with_the_same_name_keep_their_own_values() {
    let b = parse(&chart_json(
        r#"{"type":"bar","axis_config":{"categories":["T","W","T"]},"series":[{"name":"A","data":[
            {"label":"T","value":1},{"label":"W","value":2},{"label":"T","value":3}]}]}"#,
    ));
    let Block::Chart(c) = &b[0] else {
        panic!("{b:?}")
    };
    assert_eq!(c.series[0].values, [Some(1.0), Some(2.0), Some(3.0)]);
}
