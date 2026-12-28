#![allow(clippy::single_range_in_vec_init)]

//! Live formatting in the composer text input: typed markers turn into styles, styles
//! survive undo, copy and the marker round trip, mentions stay atomic.

use components::live_format::{StyleKind, StyleSet};
use components::text_input::{Backspace, Copy, Paste, Redo, SelectAll, Selection, TextInput, Undo};
use gpui::BorrowAppContext as _;
use gpui::{
    ClipboardItem, Entity, EntityInputHandler as _, Modifiers, TestAppContext, VisualTestContext,
    point, px,
};

fn setup(cx: &mut TestAppContext) -> (Entity<TextInput>, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let (input, vcx) = cx.add_window_view(|_w, cx| {
        let mut t = TextInput::new(cx);
        t.set_live_format(true);
        t
    });
    vcx.update(|w, cx| {
        let handle = input.read(cx).focus_handle_for_test();
        w.focus(&handle, cx);
    });
    (input, vcx)
}

/// Types `s` one character at a time, the way the platform delivers keys.
fn type_str(i: &Entity<TextInput>, vcx: &mut VisualTestContext, s: &str) {
    for c in s.chars() {
        let c = c.to_string();
        vcx.update(|w, cx| i.update(cx, |t, cx| t.replace_text_in_range(None, &c, w, cx)));
    }
}

fn text(i: &Entity<TextInput>, vcx: &mut VisualTestContext) -> String {
    i.read_with(vcx, |t, _| t.text().to_string())
}

fn markup(i: &Entity<TextInput>, vcx: &mut VisualTestContext) -> String {
    i.read_with(vcx, |t, _| t.composed_markup().0)
}

fn ranges(
    i: &Entity<TextInput>,
    vcx: &mut VisualTestContext,
    kind: StyleKind,
) -> Vec<std::ops::Range<usize>> {
    i.read_with(vcx, |t, _| t.styles().ranges(kind).to_vec())
}

fn sel(i: &Entity<TextInput>, vcx: &mut VisualTestContext) -> Selection {
    i.read_with(vcx, |t, _| t.selection())
}

fn user() -> domain::Inline {
    domain::Inline::User {
        id: domain::UserId("U1".into()),
        label: None,
    }
}

#[gpui::test]
fn typing_a_marker_pair_styles_the_run(cx: &mut TestAppContext) {
    let (i, vcx) = setup(cx);
    type_str(&i, vcx, "*hi*");
    assert_eq!(text(&i, vcx), "hi");
    assert_eq!(ranges(&i, vcx, StyleKind::Bold), [0..2]);
    assert_eq!(markup(&i, vcx), "*hi*");
    assert_eq!(sel(&i, vcx), Selection::caret(2));
    // The next typed text is plain.
    type_str(&i, vcx, "!");
    assert_eq!(markup(&i, vcx), "*hi*!");
}

#[gpui::test]
fn without_live_format_markers_stay_literal(cx: &mut TestAppContext) {
    let (i, vcx) = setup(cx);
    i.update(vcx, |t, _| t.set_live_format(false));
    type_str(&i, vcx, "*hi*");
    assert_eq!(text(&i, vcx), "*hi*");
    assert!(i.read_with(vcx, |t, _| t.styles().is_empty()));
}

#[gpui::test]
fn one_undo_restores_the_raw_markers_and_redo_the_style(cx: &mut TestAppContext) {
    let (i, vcx) = setup(cx);
    type_str(&i, vcx, "*hi*");
    vcx.dispatch_action(Undo);
    assert_eq!(text(&i, vcx), "*hi*");
    assert!(i.read_with(vcx, |t, _| t.styles().is_empty()));
    assert_eq!(sel(&i, vcx), Selection::caret(4));
    // A literal `*` stays typeable: typing on does not convert again.
    type_str(&i, vcx, "x");
    assert_eq!(text(&i, vcx), "*hi*x");
    vcx.dispatch_action(Undo);
    vcx.dispatch_action(Redo);
    assert_eq!(text(&i, vcx), "*hi*x");
}

#[gpui::test]
fn redo_brings_the_style_back(cx: &mut TestAppContext) {
    let (i, vcx) = setup(cx);
    type_str(&i, vcx, "*hi*");
    vcx.dispatch_action(Undo);
    vcx.dispatch_action(Redo);
    assert_eq!(text(&i, vcx), "hi");
    assert_eq!(ranges(&i, vcx, StyleKind::Bold), [0..2]);
}

#[gpui::test]
fn typing_inside_a_code_span_does_not_convert(cx: &mut TestAppContext) {
    let (i, vcx) = setup(cx);
    type_str(&i, vcx, "`x`");
    assert_eq!(ranges(&i, vcx, StyleKind::Code), [0..1]);
    i.update(vcx, |t, cx| t.select(1..1, cx));
    type_str(&i, vcx, "*a*");
    assert_eq!(text(&i, vcx), "x*a*");
    assert!(ranges(&i, vcx, StyleKind::Bold).is_empty());
    assert_eq!(markup(&i, vcx), "`x*a*`");
}

#[gpui::test]
fn a_quote_prefix_starts_a_quote(cx: &mut TestAppContext) {
    let (i, vcx) = setup(cx);
    type_str(&i, vcx, "> q");
    assert_eq!(text(&i, vcx), "q");
    assert_eq!(ranges(&i, vcx, StyleKind::Quote), [0..1]);
    assert_eq!(markup(&i, vcx), "> q");
}

#[gpui::test]
fn a_fence_and_a_newline_start_a_code_block(cx: &mut TestAppContext) {
    let (i, vcx) = setup(cx);
    type_str(&i, vcx, "```\ncode");
    assert_eq!(text(&i, vcx), "code");
    assert_eq!(ranges(&i, vcx, StyleKind::CodeBlock), [0..4]);
    assert_eq!(markup(&i, vcx), "```\ncode\n```");
}

#[gpui::test]
fn a_toggle_at_the_caret_styles_what_is_typed_next(cx: &mut TestAppContext) {
    let (i, vcx) = setup(cx);
    type_str(&i, vcx, "a ");
    i.update(vcx, |t, cx| t.toggle_style(StyleKind::Bold, cx));
    assert!(
        i.read_with(vcx, |t, _| t.pending_styles())
            .contains(StyleKind::Bold)
    );
    type_str(&i, vcx, "hi");
    assert_eq!(ranges(&i, vcx, StyleKind::Bold), [2..4]);
    assert_eq!(markup(&i, vcx), "a *hi*");
}

#[gpui::test]
fn a_toggle_on_a_selection_styles_it_and_one_undo_reverts(cx: &mut TestAppContext) {
    let (i, vcx) = setup(cx);
    type_str(&i, vcx, "one two");
    i.update(vcx, |t, cx| {
        t.select(4..7, cx);
        t.toggle_style(StyleKind::Italic, cx);
    });
    assert_eq!(markup(&i, vcx), "one _two_");
    vcx.dispatch_action(Undo);
    assert_eq!(markup(&i, vcx), "one two");
}

#[gpui::test]
fn moving_the_caret_follows_the_style_of_the_text_before_it(cx: &mut TestAppContext) {
    let (i, vcx) = setup(cx);
    i.update(vcx, |t, cx| t.set_composed_markup("*ab* c", &[], cx));
    i.update(vcx, |t, cx| t.select(2..2, cx));
    assert_eq!(
        i.read_with(vcx, |t, _| t.pending_styles()),
        StyleSet::EMPTY.with(StyleKind::Bold)
    );
    i.update(vcx, |t, cx| t.select(4..4, cx));
    assert_eq!(i.read_with(vcx, |t, _| t.pending_styles()), StyleSet::EMPTY);
}

fn with_mention(i: &Entity<TextInput>, vcx: &mut VisualTestContext) {
    i.update(vcx, |t, cx| {
        t.set_text("a  b", cx);
        t.insert_span(2..2, "@Ana", user(), cx);
        t.select(0..0, cx);
    });
    assert_eq!(text(i, vcx), "a @Ana b");
}

#[gpui::test]
fn arrows_skip_a_mention_and_backspace_removes_it_whole(cx: &mut TestAppContext) {
    let (i, vcx) = setup(cx);
    with_mention(&i, vcx);
    vcx.simulate_keystrokes("right right");
    assert_eq!(sel(&i, vcx), Selection::caret(2));
    vcx.simulate_keystrokes("right");
    assert_eq!(sel(&i, vcx), Selection::caret(6));
    vcx.dispatch_action(Backspace);
    assert_eq!(text(&i, vcx), "a  b");
    assert!(i.read_with(vcx, |t, _| t.spans().is_empty()));
}

#[gpui::test]
fn shift_arrows_select_a_mention_edge_to_edge(cx: &mut TestAppContext) {
    let (i, vcx) = setup(cx);
    with_mention(&i, vcx);
    i.update(vcx, |t, cx| t.select(2..2, cx));
    vcx.simulate_keystrokes("shift-right");
    assert_eq!(sel(&i, vcx), Selection { anchor: 2, head: 6 });
}

#[gpui::test]
fn a_double_click_on_a_mention_selects_all_of_it(cx: &mut TestAppContext) {
    let (i, vcx) = setup(cx);
    i.update(vcx, |t, cx| {
        t.set_text("", cx);
        t.insert_span(0..0, "@Ana Lopez", user(), cx);
    });
    vcx.run_until_parked();
    let b = vcx.debug_bounds("text-input").expect("painted");
    let p = point(b.left() + px(30.0), b.top() + px(6.0));
    vcx.simulate_click(p, Modifiers::none());
    vcx.simulate_event(gpui::MouseDownEvent {
        position: p,
        modifiers: Modifiers::none(),
        button: gpui::MouseButton::Left,
        click_count: 2,
        first_mouse: false,
    });
    vcx.simulate_event(gpui::MouseUpEvent {
        position: p,
        modifiers: Modifiers::none(),
        button: gpui::MouseButton::Left,
        click_count: 2,
    });
    assert_eq!(sel(&i, vcx).range(), 0..10);
}

#[gpui::test]
fn copy_puts_the_markers_on_the_clipboard(cx: &mut TestAppContext) {
    let (i, vcx) = setup(cx);
    i.update(vcx, |t, cx| t.set_composed_markup("a *bold* b", &[], cx));
    vcx.dispatch_action(SelectAll);
    vcx.dispatch_action(Copy);
    assert_eq!(
        vcx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("a *bold* b")
    );
}

#[gpui::test]
fn paste_inserts_plain_text_without_converting(cx: &mut TestAppContext) {
    let (i, vcx) = setup(cx);
    vcx.write_to_clipboard(ClipboardItem::new_string("*x*".into()));
    vcx.dispatch_action(Paste);
    assert_eq!(text(&i, vcx), "*x*");
    assert!(i.read_with(vcx, |t, _| t.styles().is_empty()));
}

#[gpui::test]
fn composition_text_never_converts(cx: &mut TestAppContext) {
    let (i, vcx) = setup(cx);
    vcx.update(|w, cx| {
        i.update(cx, |t, cx| {
            t.replace_and_mark_text_in_range(None, "*hi*", None, w, cx)
        })
    });
    assert_eq!(text(&i, vcx), "*hi*");
    assert!(i.read_with(vcx, |t, _| t.styles().is_empty()));
    vcx.update(|w, cx| i.update(cx, |t, cx| t.replace_text_in_range(None, "*hi*", w, cx)));
    assert!(i.read_with(vcx, |t, _| t.styles().is_empty()));
}

#[gpui::test]
fn composed_markup_round_trips(cx: &mut TestAppContext) {
    let (i, vcx) = setup(cx);
    let src = "*a* _b_ ~c~ `d`\n> q\n```\nx\n```";
    i.update(vcx, |t, cx| t.set_composed_markup(src, &[], cx));
    assert_eq!(markup(&i, vcx), src);
    assert_eq!(text(&i, vcx), "a b c d\nq\nx");
}

#[gpui::test]
fn every_style_and_a_mention_paint_and_lay_out(cx: &mut TestAppContext) {
    let (i, vcx) = setup(cx);
    i.update(vcx, |t, cx| {
        t.set_composed_markup("*b* _i_ ~s~ `c`\n> q\n```\nx\n```\n", &[], cx);
        let end = t.text().len();
        t.insert_span(end..end, "@Ana", user(), cx);
        t.toggle_style(StyleKind::Underline, cx);
    });
    vcx.run_until_parked();
    let b = vcx.debug_bounds("text-input").expect("painted");
    assert!(b.size.height > px(0.0));
    let len = i.read_with(vcx, |t, _| t.text().len());
    let utf16 = i.read_with(vcx, |t, _| t.text().encode_utf16().count());
    let mention =
        vcx.update(|w, cx| i.update(cx, |t, cx| t.bounds_for_range(utf16 - 4..utf16, b, w, cx)));
    assert!(mention.is_some_and(|m| m.size.width > px(0.0)), "{len}");
    // The caret stays at an edge of the mention.
    vcx.simulate_keystrokes("left");
    assert_eq!(sel(&i, vcx), Selection::caret(len - 4));
}

#[gpui::test]
fn frames_without_a_change_reuse_the_format_looks(cx: &mut TestAppContext) {
    let (i, vcx) = setup(cx);
    vcx.update(|_, cx| i.update(cx, |t, cx| t.set_composed_markup("a *bold* word", &[], cx)));
    vcx.run_until_parked();
    let after_first = i.read_with(vcx, |t, _| t.format_builds());
    assert!(after_first >= 1, "the styled text is built once");
    for _ in 0..3 {
        vcx.update(|w, cx| {
            i.update(cx, |_, cx| cx.notify());
            w.refresh();
        });
        vcx.run_until_parked();
    }
    assert_eq!(
        i.read_with(vcx, |t, _| t.format_builds()),
        after_first,
        "repaints with the same text, spans and styles rebuild nothing"
    );
    // Typing changes the revision: built again.
    type_str(&i, vcx, "x");
    vcx.run_until_parked();
    assert!(i.read_with(vcx, |t, _| t.format_builds()) > after_first);
}

#[gpui::test]
fn a_code_font_change_rebuilds_the_looks_of_the_input_itself(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let paths = settings::ConfigPaths::at(dir.path().join("cfg"));
    std::fs::create_dir_all(&paths.root).unwrap();
    std::fs::write(&paths.settings, "{}").unwrap();
    let file = paths.settings.clone();
    cx.update(|cx| cx.set_global(settings::SettingsStore::load(paths)));
    let (i, vcx) = setup(cx);
    vcx.update(|_, cx| i.update(cx, |t, cx| t.set_composed_markup("a `code` b", &[], cx)));
    vcx.run_until_parked();
    let before = i.read_with(vcx, |t, _| t.format_builds());
    std::fs::write(&file, r#"{"buffer_font_family": "Menlo"}"#).unwrap();
    vcx.update(|_, cx| {
        cx.update_global::<settings::SettingsStore, _>(|s, _| {
            s.reload();
        })
    });
    vcx.run_until_parked();
    assert!(
        i.read_with(vcx, |t, _| t.format_builds()) > before,
        "the input repaints with the new code font"
    );
}

/// A token the theme does not style gets no look, so the composer draws no run of
/// its own for it.
#[gpui::test]
fn a_code_block_makes_no_look_for_a_class_the_theme_leaves_unset(cx: &mut TestAppContext) {
    let (i, vcx) = setup(cx);
    let code = "```\npub fn main() {\n    let x = a.b + 1;\n}\n```";
    vcx.update(|_, cx| i.update(cx, |t, cx| t.set_composed_markup(code, &[], cx)));
    let tokens = |vcx: &mut VisualTestContext| {
        vcx.run_until_parked();
        i.read_with(vcx, |t, _| {
            let text = t.text();
            t.syntax_looks()
                .into_iter()
                .map(|r| text[r].to_string())
                .collect::<Vec<_>>()
        })
    };
    let styled = ["pub", "fn", "main", "let", "1"];

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("one.json"),
        r##"{ "themes": [ { "name": "Operators", "appearance": "light", "style": {
            "syntax": { "operator": { "color": "#ff0000" } } } } ] }"##,
    )
    .unwrap();
    let errors = vcx
        .update(|_, cx| themes::load_user_themes(&themes::ThemeRegistry::global(cx), dir.path()));
    assert!(errors.is_empty(), "{errors:?}");
    let apply = |vcx: &mut VisualTestContext, name: &str| {
        let mut s = settings::Settings::default();
        s.theme.mode = settings::ThemeMode::Light;
        s.theme.light = name.to_string();
        vcx.update(|w, cx| {
            assert!(themes::apply(cx, &s).is_none(), "{name}");
            w.refresh();
        });
    };

    for name in [
        "Parla Light",
        "Parla Dark",
        "Parla High Contrast Light",
        "Parla High Contrast Dark",
    ] {
        apply(vcx, name);
        assert_eq!(tokens(vcx), styled, "{name}");
    }
    apply(vcx, "Operators");
    let with_operators = tokens(vcx);
    assert!(
        with_operators.iter().any(|t| t == "+"),
        "{with_operators:?}"
    );
    assert!(
        !with_operators.iter().any(|t| t == "x"),
        "{with_operators:?}"
    );
}
