//! The Settings controls: switch, segmented control, choice card and select
//! react to a click and to Enter or Space on the focused control.

use components::controls::on_activate_app;
use components::settings_controls::{
    ThemePreview, add_keyword, choice_card, density_card, keyword_chip, keyword_field, notice,
    parse_time, radio_card, searchable_select, segment, segmented, select, select_matches,
    select_option, select_trigger, settings_row, switch, theme_card, time_field,
};
use components::text_input::TextInput;
use gpui::{
    Context, Entity, IntoElement, Modifiers, Render, TestAppContext, VisualTestContext, Window,
    div, prelude::*,
};
use themes::ActiveTheme as _;

struct Host {
    on: bool,
    picked: usize,
    card: bool,
    open: bool,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = *cx.theme().colors();
        let this = cx.entity();
        let toggle = {
            let this = this.clone();
            on_activate_app(
                switch(
                    "sw",
                    self.on,
                    &colors,
                    themes::parla_tokens(cx.theme()).switch_thumb,
                ),
                move |_, cx| {
                    this.update(cx, |h, cx| {
                        h.on = !h.on;
                        cx.notify();
                    })
                },
            )
        };
        let segs = (0..3).map(|i| {
            let this = this.clone();
            on_activate_app(
                segment(
                    format!("seg-{i}"),
                    format!("S{i}"),
                    self.picked == i,
                    &colors,
                ),
                move |_, cx| {
                    this.update(cx, |h, cx| {
                        h.picked = i;
                        cx.notify();
                    })
                },
            )
        });
        let card = {
            let this = this.clone();
            on_activate_app(
                choice_card(
                    "card",
                    "Title",
                    "Body",
                    self.card,
                    &colors,
                    colors.text_muted,
                ),
                move |_, cx| {
                    this.update(cx, |h, cx| {
                        h.card = true;
                        cx.notify();
                    })
                },
            )
        };
        let select = {
            let this = this.clone();
            on_activate_app(
                select_trigger("sel", "System", self.open, &colors),
                move |_, cx| {
                    this.update(cx, |h, cx| {
                        h.open = !h.open;
                        cx.notify();
                    })
                },
            )
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(toggle)
            .child(segmented(segs, &colors))
            .child(card)
            .child(select)
            .children(
                self.open
                    .then(|| select_option("opt", "English", false, &colors)),
            )
    }
}

fn setup(cx: &mut TestAppContext) -> (Entity<Host>, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    cx.add_window_view(|_, _| Host {
        on: false,
        picked: 0,
        card: false,
        open: false,
    })
}

/// Moves the focus along the tab stops `n` times (the window's own Tab key).
fn next(cx: &mut VisualTestContext, n: usize) {
    for _ in 0..n {
        cx.update(|w, cx| w.focus_next(cx));
    }
}

fn click(cx: &mut VisualTestContext, id: &'static str) {
    let b = cx.debug_bounds(id).unwrap_or_else(|| panic!("{id} drawn"));
    cx.simulate_click(b.center(), Modifiers::none());
}

#[gpui::test]
fn switch_toggles_on_click(cx: &mut TestAppContext) {
    let (host, cx) = setup(cx);
    click(cx, "sw");
    assert!(host.read_with(cx, |h, _| h.on));
    click(cx, "sw");
    assert!(!host.read_with(cx, |h, _| h.on));
}

#[gpui::test]
fn switch_toggles_with_keyboard(cx: &mut TestAppContext) {
    let (host, cx) = setup(cx);
    next(cx, 1);
    cx.simulate_keystrokes("enter");
    assert!(
        host.read_with(cx, |h, _| h.on),
        "enter on the first tab stop"
    );
    cx.simulate_keystrokes("space");
    assert!(!host.read_with(cx, |h, _| h.on));
}

#[gpui::test]
fn segmented_picks_the_clicked_segment(cx: &mut TestAppContext) {
    let (host, cx) = setup(cx);
    click(cx, "seg-2");
    assert_eq!(host.read_with(cx, |h, _| h.picked), 2);
    click(cx, "seg-1");
    assert_eq!(host.read_with(cx, |h, _| h.picked), 1);
}

#[gpui::test]
fn card_selects_and_select_opens(cx: &mut TestAppContext) {
    let (host, cx) = setup(cx);
    click(cx, "card");
    assert!(host.read_with(cx, |h, _| h.card));
    assert!(cx.debug_bounds("opt").is_none());
    click(cx, "sel");
    assert!(host.read_with(cx, |h, _| h.open));
    assert!(cx.debug_bounds("opt").is_some(), "the list is shown");
}

#[gpui::test]
fn every_control_is_a_tab_stop(cx: &mut TestAppContext) {
    let (host, cx) = setup(cx);
    // switch, 3 segments, card, select: tab through them and pick the last.
    next(cx, 6);
    cx.simulate_keystrokes("enter");
    assert!(
        host.read_with(cx, |h, _| h.open),
        "sixth stop is the select"
    );
}

/// A Settings row in a narrow column with a long (pseudo-locale) label.
struct PseudoNarrowRow;

impl Render for PseudoNarrowRow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = *cx.theme().colors();
        div().w(gpui::px(320.0)).child(settings_row(
            "[Ïñţéŕƒåçé ļåñĝûåĝé one two three four five six seven]",
            None,
            div()
                .debug_selector(|| "row-control".into())
                .w(themes::metrics::LAYOUT_FIELD_MD)
                .h(themes::metrics::layout_row_compact()),
            &colors,
            colors.text_muted,
        ))
    }
}

#[gpui::test]
fn a_long_label_keeps_its_width_and_the_control_wraps_below(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let (_, cx) = cx.add_window_view(|_, _| PseudoNarrowRow);
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let label = cx.debug_bounds("settings-row-label").expect("label drawn");
    let control = cx.debug_bounds("row-control").expect("control drawn");
    assert!(
        label.size.width >= themes::metrics::LAYOUT_SETTINGS_ROW_LABEL_MIN,
        "the label never shrinks to a few letters: {label:?}"
    );
    assert!(
        control.top() >= label.bottom(),
        "the control moves below the label: {label:?} {control:?}"
    );
}

#[test]
fn parse_time_accepts_24_hour_times_and_pads_them() {
    assert_eq!(parse_time("20:00").as_deref(), Some("20:00"));
    assert_eq!(parse_time(" 8:05 ").as_deref(), Some("08:05"));
    assert_eq!(parse_time("00:00").as_deref(), Some("00:00"));
    assert_eq!(parse_time("23:59").as_deref(), Some("23:59"));
    for bad in [
        "", "24:00", "12:60", "12:5", "1200", "ab:cd", "1:2:3", "-1:00", "12:",
    ] {
        assert_eq!(parse_time(bad), None, "{bad:?}");
    }
}

#[test]
fn add_keyword_trims_and_refuses_blank_and_duplicates() {
    let words = vec!["Release".to_string()];
    assert_eq!(
        add_keyword(&words, "  on-call "),
        Some(vec!["Release".into(), "on-call".into()])
    );
    assert_eq!(add_keyword(&words, "   "), None);
    assert_eq!(add_keyword(&words, "release"), None, "case is ignored");
    assert_eq!(add_keyword(&words, "RELEASE"), None, "lowercase compare");
    let padded = vec![" Straße ".to_string()];
    assert_eq!(
        add_keyword(&padded, "straße"),
        None,
        "existing entries are trimmed"
    );
    assert_eq!(add_keyword(&[], "design review").unwrap().len(), 1);
}

struct Cards {
    picked: &'static str,
    removed: Vec<usize>,
    words: Vec<String>,
    input: Entity<TextInput>,
    time: Entity<TextInput>,
}

impl Render for Cards {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = *cx.theme().colors();
        let this = cx.entity();
        let preview = ThemePreview {
            background: colors.background,
            sidebar: colors.panel_background,
            sidebar_text: colors.text_muted,
            text: colors.text,
            accent: colors.element_background,
            swatches: [colors.text_accent; 6],
        };
        let pick = |id: &'static str, el: gpui::Stateful<gpui::Div>| {
            let this = this.clone();
            on_activate_app(el, move |_, cx| {
                this.update(cx, |h, cx| {
                    h.picked = id;
                    cx.notify();
                })
            })
        };
        let chips: Vec<_> = self
            .words
            .iter()
            .enumerate()
            .map(|(i, w)| {
                let this = this.clone();
                on_activate_app(
                    keyword_chip(format!("kw-{i}"), w, &colors, colors.text),
                    move |_, cx| {
                        this.update(cx, |h, cx| {
                            h.removed.push(i);
                            cx.notify();
                        })
                    },
                )
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(pick(
                "theme",
                theme_card(
                    "theme",
                    "Parla Light",
                    self.picked == "theme",
                    preview,
                    &colors,
                ),
            ))
            .child(pick(
                "dens",
                density_card("dens", "Cozy", 2, true, self.picked == "dens", &colors),
            ))
            .child(pick(
                "radio",
                radio_card(
                    "radio",
                    "Nothing",
                    "Badges only",
                    self.picked == "radio",
                    &colors,
                    colors.text_muted,
                ),
            ))
            .child(keyword_field(
                chips,
                self.input.clone(),
                false,
                &colors,
                colors.border_strong,
            ))
            .child(time_field(
                "time",
                self.time.clone(),
                false,
                &colors,
                colors.border_strong,
                "JetBrains Mono".into(),
            ))
            .child(notice(
                "note",
                "Could not save",
                colors.surface_background,
                &colors,
            ))
    }
}

fn cards(cx: &mut TestAppContext) -> (Entity<Cards>, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    cx.add_window_view(|_, cx| Cards {
        picked: "",
        removed: Vec::new(),
        words: vec!["release".into(), "on-call".into()],
        input: cx.new(TextInput::new),
        time: cx.new(TextInput::new),
    })
}

#[gpui::test]
fn theme_density_and_radio_cards_activate(cx: &mut TestAppContext) {
    let (host, cx) = cards(cx);
    for id in ["theme", "dens", "radio"] {
        click(cx, id);
        assert_eq!(host.read_with(cx, |h, _| h.picked), id);
    }
    assert!(cx.debug_bounds("note").is_some(), "the notice is drawn");
}

#[gpui::test]
fn keyword_chip_removes_by_click_and_keyboard(cx: &mut TestAppContext) {
    let (host, cx) = cards(cx);
    click(cx, "kw-1");
    assert_eq!(host.read_with(cx, |h, _| h.removed.clone()), [1]);
    // The chips are the first tab stops here (after theme, density, radio).
    next(cx, 4);
    cx.simulate_keystrokes("enter");
    assert_eq!(host.read_with(cx, |h, _| h.removed.clone()), [1, 0]);
}

#[gpui::test]
fn keyword_and_time_fields_take_typed_text(cx: &mut TestAppContext) {
    let (host, cx) = cards(cx);
    assert!(cx.debug_bounds("settings-keyword-input").is_some());
    click(cx, "time");
    cx.simulate_input("8:30");
    let time = host.read_with(cx, |h, _| h.time.clone());
    assert_eq!(time.read_with(cx, |t, _| t.text().to_string()), "8:30");
    assert_eq!(parse_time("8:30").as_deref(), Some("08:30"));
}

/// A select alone in the window, at its top or its bottom edge.
struct Edge {
    bottom: bool,
    open: bool,
}

impl Render for Edge {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = *cx.theme().colors();
        let this = cx.entity();
        let trigger = {
            let this = this.clone();
            on_activate_app(
                select_trigger("edge", "System", self.open, &colors),
                move |_, cx| {
                    this.update(cx, |h, cx| {
                        h.open = !h.open;
                        cx.notify();
                    })
                },
            )
        };
        let options = self.open.then(|| {
            (0..4)
                .map(|i| select_option(format!("edge-{i}"), format!("Option {i}"), i == 0, &colors))
                .collect()
        });
        let close = this.clone();
        let el = select(
            "edge",
            trigger,
            options,
            &colors,
            move |_, cx| {
                close.update(cx, |h, cx| {
                    h.open = false;
                    cx.notify();
                })
            },
            window,
            cx,
        );
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .when(self.bottom, |d| d.justify_end())
            .child(el)
    }
}

fn open_edge(
    cx: &mut TestAppContext,
    bottom: bool,
) -> (gpui::Bounds<gpui::Pixels>, gpui::Bounds<gpui::Pixels>) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let (_, cx) = cx.add_window_view(move |_, _| Edge {
        bottom,
        open: false,
    });
    click(cx, "edge");
    let trigger = cx.debug_bounds("edge").expect("trigger drawn");
    let list = cx.debug_bounds("edge-list").expect("list drawn");
    (trigger, list)
}

#[gpui::test]
fn select_list_hangs_under_the_trigger(cx: &mut TestAppContext) {
    let (trigger, list) = open_edge(cx, false);
    assert!(list.top() >= trigger.bottom(), "{trigger:?} {list:?}");
    assert_eq!(list.right(), trigger.right(), "right-aligned with it");
}

#[gpui::test]
fn select_list_flips_above_at_the_window_bottom(cx: &mut TestAppContext) {
    let (trigger, list) = open_edge(cx, true);
    assert!(list.bottom() <= trigger.top(), "{trigger:?} {list:?}");
}

/// A settings row in a column as narrow as the Settings window's content at
/// its minimum width.
struct NarrowRow;

impl Render for NarrowRow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = *cx.theme().colors();
        let row = settings_row(
            "A settings label long enough to need the room",
            Some("Its help text sits under it".into()),
            div()
                .debug_selector(|| "row-control".into())
                .w(themes::metrics::LAYOUT_FIELD_MD)
                .h(themes::metrics::layout_row_cozy())
                .bg(colors.surface_background),
            &colors,
            colors.text_muted,
        )
        .debug_selector(|| "row".into());
        div().w(themes::metrics::layout_sidebar()).child(row)
    }
}

#[gpui::test]
fn a_narrow_settings_row_wraps_its_control_instead_of_squeezing_the_label(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let (_, cx) = cx.add_window_view(|_, _| NarrowRow);
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    let row = cx.debug_bounds("row").expect("row drawn");
    let control = cx.debug_bounds("row-control").expect("control drawn");
    assert!(
        control.left() == row.left() && control.top() > row.top(),
        "the control moves to its own line: row {row:?}, control {control:?}"
    );
}

/// A searchable select alone in the window with the first `extra` of 14
/// items, "Café" being the thirteenth.
struct Searchable {
    items: Vec<gpui::SharedString>,
    open: bool,
    picked: Option<usize>,
}

impl Searchable {
    fn new(extra: usize) -> Self {
        let mut items: Vec<gpui::SharedString> = [
            "Alpha", "Bravo", "Charlie", "Delta", "Echo", "Foxtrot", "Golf", "Hotel", "India",
            "Juliet", "Kilo", "Lima", "Café", "Mike",
        ]
        .into_iter()
        .map(Into::into)
        .collect();
        items.truncate(extra);
        Self {
            items,
            open: false,
            picked: None,
        }
    }
}

impl Render for Searchable {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = *cx.theme().colors();
        let this = cx.entity();
        let trigger = {
            let this = this.clone();
            on_activate_app(
                select_trigger("ss", "Pick", self.open, &colors),
                move |_, cx| {
                    this.update(cx, |h, cx| {
                        h.open = !h.open;
                        cx.notify();
                    })
                },
            )
        };
        let (pick, close) = (this.clone(), this.clone());
        let items = self.items.clone();
        searchable_select(
            "ss",
            trigger,
            self.open,
            &items,
            self.picked,
            |i| format!("ss-opt-{i}").into(),
            &colors,
            move |i, _, cx| {
                pick.update(cx, |h, cx| {
                    h.picked = Some(i);
                    h.open = false;
                    cx.notify();
                })
            },
            move |_, cx| {
                close.update(cx, |h, cx| {
                    h.open = false;
                    cx.notify();
                })
            },
            window,
            cx,
        )
    }
}

fn open_searchable(
    cx: &mut TestAppContext,
    items: usize,
) -> (Entity<Searchable>, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let (host, cx) = cx.add_window_view(move |_, _| Searchable::new(items));
    click(cx, "ss");
    cx.run_until_parked();
    (host, cx)
}

fn shown(cx: &mut VisualTestContext, id: &'static str) -> bool {
    cx.debug_bounds(id).is_some()
}

#[test]
fn select_matches_ignores_case_and_accents() {
    let items: Vec<gpui::SharedString> = ["Café", "Cafeteria", "Mike", "ÉCLAIR"]
        .into_iter()
        .map(Into::into)
        .collect();
    assert_eq!(select_matches(&items, "cafe"), vec![0, 1]);
    assert_eq!(select_matches(&items, "CAFÉ"), vec![0, 1]);
    assert_eq!(select_matches(&items, "eclair"), vec![3]);
    assert_eq!(select_matches(&items, " ik "), vec![2]);
    assert_eq!(select_matches(&items, ""), vec![0, 1, 2, 3]);
    assert!(select_matches(&items, "zzz").is_empty());
}

#[gpui::test]
fn a_long_select_shows_a_search_field_focused_on_open(cx: &mut TestAppContext) {
    let (_, cx) = open_searchable(cx, 14);
    assert!(shown(cx, "ss-search"));
    // Typing lands in the field without a click: it has the focus.
    cx.simulate_input("cafe");
    cx.run_until_parked();
    assert!(shown(cx, "ss-opt-12"));
    assert!(!shown(cx, "ss-opt-0"));
}

#[gpui::test]
fn a_short_select_has_no_search_field(cx: &mut TestAppContext) {
    let (_, cx) = open_searchable(cx, 12);
    assert!(shown(cx, "ss-opt-0"));
    assert!(!shown(cx, "ss-search"));
}

#[gpui::test]
fn typing_ignores_case_and_accents(cx: &mut TestAppContext) {
    let (_, cx) = open_searchable(cx, 14);
    cx.simulate_input("CAFE");
    cx.run_until_parked();
    assert!(shown(cx, "ss-opt-12"));
    assert!(!shown(cx, "ss-opt-13"));
}

#[gpui::test]
fn down_then_enter_picks_the_filtered_item_by_its_original_index(cx: &mut TestAppContext) {
    let (host, cx) = open_searchable(cx, 14);
    cx.simulate_input("cafe");
    cx.run_until_parked();
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    assert_eq!(host.read_with(cx, |h, _| h.picked), Some(12));
    assert!(!host.read_with(cx, |h, _| h.open));
}

#[gpui::test]
fn enter_in_the_field_picks_the_first_match(cx: &mut TestAppContext) {
    let (host, cx) = open_searchable(cx, 14);
    cx.simulate_input("mi");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(host.read_with(cx, |h, _| h.picked), Some(13));
}

#[gpui::test]
fn no_match_shows_an_empty_row_and_enter_picks_nothing(cx: &mut TestAppContext) {
    let (host, cx) = open_searchable(cx, 14);
    cx.simulate_input("zzz");
    cx.run_until_parked();
    assert!(shown(cx, "ss-empty"));
    assert!(!shown(cx, "ss-opt-0"));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(host.read_with(cx, |h, _| h.picked), None);
    assert!(host.read_with(cx, |h, _| h.open));
}

#[gpui::test]
fn escape_closes_and_returns_the_focus_to_the_trigger(cx: &mut TestAppContext) {
    let (host, cx) = open_searchable(cx, 14);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(!host.read_with(cx, |h, _| h.open));
    // The trigger has the focus again: Enter opens the list, and the search
    // starts empty.
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(host.read_with(cx, |h, _| h.open));
    assert!(shown(cx, "ss-opt-0"));
}

#[test]
fn wave_levels_map_to_the_spacing_scale() {
    use components::settings_controls::wave_height;
    use themes::metrics::*;
    let heights: Vec<_> = (0..=6).map(wave_height).collect();
    assert_eq!(
        heights,
        [
            SPACE_1, SPACE_2, SPACE_3, SPACE_4, SPACE_5, SPACE_6, SPACE_7
        ]
    );
    assert_eq!(wave_height(200), SPACE_7, "a level past the top is clamped");
}

#[gpui::test]
fn a_space_press_toggles_a_switch_once(cx: &mut TestAppContext) {
    let (host, cx) = setup(cx);
    next(cx, 1);
    cx.run_until_parked();
    crate::common::hold_key(cx, "space", 0);
    assert!(host.read_with(cx, |h, _| h.on), "it stays on");
    crate::common::hold_key(cx, "space", 3);
    assert!(!host.read_with(cx, |h, _| h.on), "one toggle while held");
}
