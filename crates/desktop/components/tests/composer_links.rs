//! The composer's link editor popover, the card on an existing link, paste-to-link and the
//! toolbar's active state (PAR-034).

use components::composer::{Link, LinkError, Paste};
use components::text_input::{SelectAll, Undo};
use components::{Completion, CompletionKind, Composer, ComposerSource};
use domain::test_support::{cid, uid};
use domain::{Capabilities, ComposedSpan, ConversationId, Inline, MessageWindow, UserId};
use gpui::{AppContext as _, Entity, Focusable as _, TestAppContext, VisualTestContext};

struct Src {
    me: UserId,
    caps: Capabilities,
}

impl ComposerSource for Src {
    fn window(&self, _: &ConversationId) -> Option<&MessageWindow> {
        None
    }
    fn self_user(&self) -> Option<&UserId> {
        Some(&self.me)
    }
    fn capabilities(&self) -> &Capabilities {
        &self.caps
    }
    fn completions(&self, kind: CompletionKind, query: &str) -> Vec<Completion> {
        if !matches!(kind, CompletionKind::Person) || !"ana lopez".contains(&query.to_lowercase()) {
            return Vec::new();
        }
        vec![Completion {
            label: "@Ana Lopez".into(),
            detail: None,
            members: None,
            members_label: None,
            image: None,
            inline: Inline::User {
                id: uid("U1"),
                label: None,
            },
        }]
    }
}

type View = Entity<Composer<Src>>;

fn setup(cx: &mut TestAppContext) -> (View, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let src = cx.new(|_| Src {
        me: uid("u0"),
        caps: Capabilities::default(),
    });
    let (view, vcx) = cx.add_window_view(move |_w, cx| Composer::new(src, cid("C1"), cx));
    vcx.update(|w, cx| {
        // Focus events go out only for an active window.
        w.activate_window();
        let h = view.read(cx).focus_handle(cx);
        w.focus(&h, cx);
    });
    (view, vcx)
}

fn text(v: &View, vcx: &mut VisualTestContext) -> String {
    v.read_with(vcx, |c, cx| c.text(cx).to_string())
}

fn select(v: &View, vcx: &mut VisualTestContext, r: std::ops::Range<usize>) {
    let input = v.read_with(vcx, |c, _| c.input().clone());
    vcx.update(|_, cx| input.update(cx, |i, cx| i.select(r, cx)));
}

fn sel(v: &View, vcx: &mut VisualTestContext) -> std::ops::Range<usize> {
    v.read_with(vcx, |c, cx| c.input().read(cx).selection().range())
}

fn spans(v: &View, vcx: &mut VisualTestContext) -> Vec<ComposedSpan> {
    v.read_with(vcx, |c, cx| c.composed(cx).spans)
}

fn drawn(vcx: &mut VisualTestContext, selector: &'static str) -> bool {
    vcx.run_until_parked();
    vcx.debug_bounds(selector).is_some()
}

fn click(vcx: &mut VisualTestContext, selector: &'static str) {
    vcx.run_until_parked();
    let b = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    vcx.simulate_click(b.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
}

fn field(v: &View, vcx: &mut VisualTestContext, url: bool) -> String {
    v.read_with(vcx, |c, cx| {
        let f = if url {
            c.link_editor_url()
        } else {
            c.link_editor_text()
        };
        f.expect("editor open").read(cx).text().to_string()
    })
}

fn focus_in(v: &View, vcx: &mut VisualTestContext) -> &'static str {
    vcx.update(|w, cx| {
        let c = v.read(cx);
        let is = |e: Option<Entity<components::text_input::TextInput>>| {
            e.is_some_and(|e| e.read(cx).focus_handle(cx).is_focused(w))
        };
        if is(c.link_editor_url()) {
            "url"
        } else if is(c.link_editor_text()) {
            "text"
        } else if c.input().read(cx).focus_handle(cx).is_focused(w) {
            "input"
        } else {
            "other"
        }
    })
}

fn link(url: &str, label: Option<&str>) -> Inline {
    Inline::Link {
        url: url.into(),
        label: label.map(Into::into),
        style: Default::default(),
    }
}

/// "see docs now" with `docs` selected and the editor open.
fn open_on_docs(cx: &mut TestAppContext) -> (View, &mut VisualTestContext) {
    let (v, vcx) = setup(cx);
    vcx.simulate_input("see docs now");
    select(&v, vcx, 4..8);
    vcx.dispatch_action(Link);
    vcx.run_until_parked();
    (v, vcx)
}

/// "see docs now" with `docs` already a link and the caret inside it.
fn with_link(cx: &mut TestAppContext) -> (View, &mut VisualTestContext) {
    let (v, vcx) = setup(cx);
    vcx.simulate_input("see docs now");
    let input = v.read_with(vcx, |c, _| c.input().clone());
    vcx.update(|_, cx| {
        input.update(cx, |i, cx| {
            i.insert_span(4..8, "docs", link("https://old.test/", Some("docs")), cx)
        })
    });
    select(&v, vcx, 6..6);
    vcx.run_until_parked();
    (v, vcx)
}

#[gpui::test]
fn opening_with_a_selection_prefills_the_text_and_focuses_the_url(cx: &mut TestAppContext) {
    let (v, vcx) = open_on_docs(cx);
    assert!(drawn(vcx, "composer-link-editor"));
    assert_eq!(field(&v, vcx, false), "docs");
    assert_eq!(field(&v, vcx, true), "");
    assert_eq!(focus_in(&v, vcx), "url");
}

#[gpui::test]
fn opening_on_a_caret_focuses_the_text(cx: &mut TestAppContext) {
    let (v, vcx) = setup(cx);
    vcx.simulate_input("go ");
    vcx.dispatch_action(Link);
    vcx.run_until_parked();
    assert_eq!(field(&v, vcx, false), "");
    assert_eq!(focus_in(&v, vcx), "text");
}

#[gpui::test]
fn a_clipboard_url_prefills_a_new_link(cx: &mut TestAppContext) {
    let (v, vcx) = setup(cx);
    vcx.write_to_clipboard(gpui::ClipboardItem::new_string("www.example.com/x".into()));
    vcx.simulate_input("see docs now");
    select(&v, vcx, 4..8);
    vcx.dispatch_action(Link);
    assert_eq!(field(&v, vcx, true), "https://www.example.com/x");
    // Plain words on the clipboard are not a link.
    vcx.simulate_keystrokes("escape");
    vcx.write_to_clipboard(gpui::ClipboardItem::new_string("hello there".into()));
    vcx.dispatch_action(Link);
    assert_eq!(field(&v, vcx, true), "");
}

#[gpui::test]
fn save_is_disabled_while_invalid_and_the_message_is_shown(cx: &mut TestAppContext) {
    let (v, vcx) = open_on_docs(cx);
    // Empty: Save is out, and the message waits for a save attempt.
    assert!(!drawn(vcx, "composer-link-error"));
    click(vcx, "composer-link-save");
    assert!(spans(&v, vcx).is_empty(), "disabled Save does nothing");
    assert!(v.read_with(vcx, |c, _| c.link_prompt_open()));
    vcx.simulate_input("javascript:alert(1)");
    vcx.run_until_parked();
    assert!(drawn(vcx, "composer-link-error"));
    assert_eq!(
        v.read_with(vcx, |c, _| c.link_editor_error()),
        Some(LinkError::Invalid)
    );
    click(vcx, "composer-link-save");
    assert!(spans(&v, vcx).is_empty());
    // A valid address clears the message and enables Save.
    let url = v.read_with(vcx, |c, _| c.link_editor_url().unwrap());
    vcx.update(|_, cx| url.update(cx, |i, cx| i.set_text("example.com/a", cx)));
    vcx.run_until_parked();
    assert!(!drawn(vcx, "composer-link-error"));
    click(vcx, "composer-link-save");
    assert!(!v.read_with(vcx, |c, _| c.link_prompt_open()));
    assert_eq!(spans(&v, vcx).len(), 1);
}

#[gpui::test]
fn enter_with_an_empty_url_shows_the_empty_message(cx: &mut TestAppContext) {
    let (v, vcx) = open_on_docs(cx);
    vcx.simulate_keystrokes("enter");
    assert_eq!(
        v.read_with(vcx, |c, _| c.link_editor_error()),
        Some(LinkError::Empty)
    );
    assert!(drawn(vcx, "composer-link-error"));
    assert!(v.read_with(vcx, |c, _| c.link_prompt_open()));
}

#[gpui::test]
fn enter_saves_a_labelled_link_span(cx: &mut TestAppContext) {
    let (v, vcx) = open_on_docs(cx);
    vcx.simulate_input("example.com/a");
    vcx.simulate_keystrokes("enter");
    assert!(!v.read_with(vcx, |c, _| c.link_prompt_open()));
    assert_eq!(text(&v, vcx), "see docs now");
    assert_eq!(
        spans(&v, vcx),
        [ComposedSpan {
            range: 4..8,
            inline: link("https://example.com/a", Some("docs")),
        }]
    );
    // The caret is after the link and the message input has the focus again.
    assert_eq!(
        v.read_with(vcx, |c, cx| c.input().read(cx).selection().range()),
        8..8
    );
    vcx.run_until_parked();
    assert_eq!(focus_in(&v, vcx), "input");
}

#[gpui::test]
fn enter_in_the_text_field_saves_too_and_a_new_label_replaces_the_selection(
    cx: &mut TestAppContext,
) {
    let (v, vcx) = open_on_docs(cx);
    vcx.simulate_input("https://example.com");
    let t = v.read_with(vcx, |c, _| c.link_editor_text().unwrap());
    vcx.update(|w, cx| {
        let h = t.read(cx).focus_handle(cx);
        w.focus(&h, cx);
        t.update(cx, |i, cx| i.set_text("the docs", cx));
    });
    vcx.simulate_keystrokes("enter");
    assert_eq!(text(&v, vcx), "see the docs now");
    assert_eq!(spans(&v, vcx)[0].range, 4..12);
}

#[gpui::test]
fn escape_closes_and_refocuses_the_input(cx: &mut TestAppContext) {
    let (v, vcx) = open_on_docs(cx);
    vcx.simulate_input("example.com");
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert!(!v.read_with(vcx, |c, _| c.link_prompt_open()));
    assert!(!drawn(vcx, "composer-link-editor"));
    assert!(spans(&v, vcx).is_empty());
    assert_eq!(focus_in(&v, vcx), "input");
}

/// The editor with the Text field focused and a valid URL typed.
fn at_text_with_url(cx: &mut TestAppContext) -> (View, &mut VisualTestContext) {
    let (v, vcx) = open_on_docs(cx);
    vcx.simulate_input("example.com");
    let t = v.read_with(vcx, |c, _| c.link_editor_text().unwrap());
    vcx.update(|w, cx| {
        let h = t.read(cx).focus_handle(cx);
        w.focus(&h, cx);
    });
    assert_eq!(focus_in(&v, vcx), "text");
    (v, vcx)
}

#[gpui::test]
fn tab_order_is_text_url_cancel_save_and_wraps(cx: &mut TestAppContext) {
    let (v, vcx) = at_text_with_url(cx);
    vcx.simulate_keystrokes("tab");
    assert_eq!(focus_in(&v, vcx), "url");
    // Cancel comes before Save (secondary before primary).
    vcx.simulate_keystrokes("tab");
    assert_eq!(focus_in(&v, vcx), "other");
    vcx.simulate_keystrokes("tab");
    assert_eq!(focus_in(&v, vcx), "other");
    // Past Save the focus wraps to the Text field, inside the editor.
    vcx.simulate_keystrokes("tab");
    assert_eq!(focus_in(&v, vcx), "text");
    assert!(v.read_with(vcx, |c, _| c.link_prompt_open()));
}

#[gpui::test]
fn the_first_button_is_cancel(cx: &mut TestAppContext) {
    let (v, vcx) = at_text_with_url(cx);
    vcx.simulate_keystrokes("tab tab enter");
    assert!(!v.read_with(vcx, |c, _| c.link_prompt_open()));
    assert!(spans(&v, vcx).is_empty(), "Enter on Cancel saves nothing");
}

#[gpui::test]
fn the_second_button_is_save(cx: &mut TestAppContext) {
    let (v, vcx) = at_text_with_url(cx);
    vcx.simulate_keystrokes("tab tab tab enter");
    assert!(!v.read_with(vcx, |c, _| c.link_prompt_open()));
    assert_eq!(spans(&v, vcx).len(), 1);
}

#[gpui::test]
fn shift_tab_from_the_text_field_wraps_to_save(cx: &mut TestAppContext) {
    let (v, vcx) = at_text_with_url(cx);
    vcx.simulate_keystrokes("shift-tab");
    assert_eq!(focus_in(&v, vcx), "other", "wrapped inside the editor");
    assert!(v.read_with(vcx, |c, _| c.link_prompt_open()));
    vcx.simulate_keystrokes("enter");
    assert_eq!(spans(&v, vcx).len(), 1, "the last stop is Save");
}

#[gpui::test]
fn shift_tab_walks_back_through_the_editor(cx: &mut TestAppContext) {
    let (v, vcx) = at_text_with_url(cx);
    vcx.simulate_keystrokes("tab tab tab");
    // Save, Cancel, URL, Text.
    vcx.simulate_keystrokes("shift-tab shift-tab");
    assert_eq!(focus_in(&v, vcx), "url");
    vcx.simulate_keystrokes("shift-tab");
    assert_eq!(focus_in(&v, vcx), "text");
}

#[gpui::test]
fn the_save_button_is_a_tab_stop_that_saves(cx: &mut TestAppContext) {
    let (v, vcx) = open_on_docs(cx);
    vcx.simulate_input("example.com");
    vcx.simulate_keystrokes("tab tab enter");
    assert!(!v.read_with(vcx, |c, _| c.link_prompt_open()));
    assert_eq!(spans(&v, vcx).len(), 1);
}

#[gpui::test]
fn focusing_the_message_input_closes_the_editor(cx: &mut TestAppContext) {
    let (v, vcx) = open_on_docs(cx);
    vcx.simulate_input("example.com");
    // A frame with the focus in the editor, then one with it back in the message input.
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let input = v.read_with(vcx, |c, _| c.input().clone());
    vcx.update(|w, cx| {
        let h = input.read(cx).focus_handle(cx);
        w.focus(&h, cx);
    });
    // The focus change is seen when the frame is drawn; the editor is gone from the next.
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    vcx.run_until_parked();
    assert!(!drawn(vcx, "composer-link-editor"));
    assert!(!v.read_with(vcx, |c, _| c.link_prompt_open()));
    assert!(spans(&v, vcx).is_empty(), "nothing was saved");
    assert_eq!(focus_in(&v, vcx), "input");
}

#[gpui::test]
fn opening_the_editor_closes_an_open_mention_list(cx: &mut TestAppContext) {
    let (v, vcx) = setup(cx);
    vcx.simulate_input("@An");
    assert!(v.read_with(vcx, |c, _| c.completion_items().is_some()));
    vcx.dispatch_action(Link);
    vcx.run_until_parked();
    assert!(v.read_with(vcx, |c, _| c.link_prompt_open()));
    assert!(v.read_with(vcx, |c, _| c.completion_items().is_none()));
    // Enter in the editor saves the link and does not pick the mention.
    vcx.simulate_input("go");
    vcx.simulate_keystrokes("tab");
    vcx.simulate_input("example.com");
    vcx.simulate_keystrokes("enter");
    assert!(!v.read_with(vcx, |c, _| c.link_prompt_open()));
    assert_eq!(spans(&v, vcx).len(), 1);
    assert!(matches!(spans(&v, vcx)[0].inline, Inline::Link { .. }));
}

#[gpui::test]
fn the_toolbar_button_toggles_the_editor_and_cancel_closes_it(cx: &mut TestAppContext) {
    let (v, vcx) = setup(cx);
    vcx.simulate_input("see docs now");
    select(&v, vcx, 4..8);
    click(vcx, "fmt-link");
    assert!(v.read_with(vcx, |c, _| c.link_prompt_open()));
    assert!(drawn(vcx, "composer-link-editor"));
    // The toolbar button again closes it (the press outside must not reopen it).
    click(vcx, "fmt-link");
    assert!(!v.read_with(vcx, |c, _| c.link_prompt_open()));
    // The Cancel button closes it.
    click(vcx, "fmt-link");
    assert!(v.read_with(vcx, |c, _| c.link_prompt_open()));
    click(vcx, "composer-link-cancel");
    assert!(!v.read_with(vcx, |c, _| c.link_prompt_open()));
}

#[gpui::test]
fn editing_an_existing_link_replaces_its_url_and_keeps_one_span(cx: &mut TestAppContext) {
    let (v, vcx) = with_link(cx);
    assert!(drawn(vcx, "composer-link-card"));
    click(vcx, "composer-link-edit");
    assert!(v.read_with(vcx, |c, _| c.link_prompt_open()));
    assert!(v.read_with(vcx, |c, _| c.link_editor_editing_existing()));
    assert_eq!(field(&v, vcx, false), "docs");
    assert_eq!(field(&v, vcx, true), "https://old.test/");
    let url = v.read_with(vcx, |c, _| c.link_editor_url().unwrap());
    vcx.update(|_, cx| url.update(cx, |i, cx| i.set_text("new.test", cx)));
    vcx.simulate_keystrokes("enter");
    assert_eq!(text(&v, vcx), "see docs now");
    assert_eq!(
        spans(&v, vcx),
        [ComposedSpan {
            range: 4..8,
            inline: link("https://new.test", Some("docs")),
        }]
    );
}

#[gpui::test]
fn the_card_shows_on_a_link_and_hides_off_it_and_on_escape(cx: &mut TestAppContext) {
    let (v, vcx) = with_link(cx);
    assert!(drawn(vcx, "composer-link-card"));
    assert_eq!(
        v.read_with(vcx, |c, _| c.link_card_url().map(|u| u.to_string())),
        Some("https://old.test/".to_string())
    );
    vcx.simulate_keystrokes("escape");
    assert!(!drawn(vcx, "composer-link-card"));
    select(&v, vcx, 0..0);
    assert!(!drawn(vcx, "composer-link-card"));
    select(&v, vcx, 5..5);
    assert!(drawn(vcx, "composer-link-card"), "the caret came back");
}

#[gpui::test]
fn typing_at_the_end_of_a_link_hides_the_card(cx: &mut TestAppContext) {
    let (v, vcx) = with_link(cx);
    select(&v, vcx, 8..8);
    vcx.run_until_parked();
    assert!(drawn(vcx, "composer-link-card"));
    vcx.simulate_input("!");
    assert!(!drawn(vcx, "composer-link-card"));
}

#[gpui::test]
fn remove_link_keeps_the_text_and_drops_the_span(cx: &mut TestAppContext) {
    let (v, vcx) = with_link(cx);
    click(vcx, "composer-link-remove");
    assert_eq!(text(&v, vcx), "see docs now");
    assert!(spans(&v, vcx).is_empty());
    assert!(!drawn(vcx, "composer-link-card"));
    vcx.dispatch_action(Undo);
    assert_eq!(spans(&v, vcx).len(), 1, "undo restores the link");
}

#[gpui::test]
fn copy_link_writes_the_url_to_the_clipboard(cx: &mut TestAppContext) {
    let (_v, vcx) = with_link(cx);
    vcx.write_to_clipboard(gpui::ClipboardItem::new_string("other".into()));
    click(vcx, "composer-link-copy");
    assert_eq!(
        vcx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("https://old.test/")
    );
}

#[gpui::test]
fn pasting_a_url_over_a_selection_makes_a_link_and_undo_restores_the_text(cx: &mut TestAppContext) {
    let (v, vcx) = setup(cx);
    vcx.simulate_input("see docs now");
    select(&v, vcx, 4..8);
    vcx.write_to_clipboard(gpui::ClipboardItem::new_string(
        "https://example.com/p".into(),
    ));
    vcx.dispatch_action(Paste);
    assert!(!v.read_with(vcx, |c, _| c.link_prompt_open()));
    assert_eq!(text(&v, vcx), "see docs now");
    assert_eq!(
        spans(&v, vcx),
        [ComposedSpan {
            range: 4..8,
            inline: link("https://example.com/p", Some("docs")),
        }]
    );
    vcx.dispatch_action(Undo);
    assert_eq!(text(&v, vcx), "see docs now");
    assert!(spans(&v, vcx).is_empty());
}

#[gpui::test]
fn pasting_a_url_with_no_selection_inserts_the_text(cx: &mut TestAppContext) {
    let (v, vcx) = setup(cx);
    vcx.simulate_input("go ");
    vcx.write_to_clipboard(gpui::ClipboardItem::new_string(
        "https://example.com/p".into(),
    ));
    vcx.dispatch_action(Paste);
    assert_eq!(text(&v, vcx), "go https://example.com/p");
    assert!(spans(&v, vcx).is_empty());
}

#[gpui::test]
fn pasting_words_over_a_selection_replaces_it_as_before(cx: &mut TestAppContext) {
    let (v, vcx) = setup(cx);
    vcx.simulate_input("see docs now");
    vcx.dispatch_action(SelectAll);
    vcx.write_to_clipboard(gpui::ClipboardItem::new_string("hello".into()));
    vcx.dispatch_action(Paste);
    assert_eq!(text(&v, vcx), "hello");
    assert!(spans(&v, vcx).is_empty());
}

#[gpui::test]
fn the_toolbar_button_is_active_while_the_caret_is_in_a_link(cx: &mut TestAppContext) {
    let (v, vcx) = with_link(cx);
    assert!(v.read_with(vcx, |c, _| c.link_active()));
    select(&v, vcx, 0..0);
    vcx.run_until_parked();
    assert!(!v.read_with(vcx, |c, _| c.link_active()));
    select(&v, vcx, 5..5);
    vcx.run_until_parked();
    assert!(v.read_with(vcx, |c, _| c.link_active()));
}

/// "see docs now" with `docs` a link and a card showing; `url`/`label` as given.
fn with_span<'a>(
    cx: &'a mut TestAppContext,
    url: &str,
    label: Option<&str>,
    shown: &str,
) -> (View, &'a mut VisualTestContext) {
    let (v, vcx) = setup(cx);
    vcx.simulate_input(&format!("see {shown} now"));
    let input = v.read_with(vcx, |c, _| c.input().clone());
    let end = 4 + shown.len();
    vcx.update(|_, cx| {
        input.update(cx, |i, cx| {
            i.insert_span(4..end, shown, link(url, label), cx)
        })
    });
    select(&v, vcx, 6..6);
    vcx.run_until_parked();
    (v, vcx)
}

#[gpui::test]
fn open_link_opens_a_web_url_through_the_safe_opener(cx: &mut TestAppContext) {
    let (_v, vcx) = with_link(cx);
    click(vcx, "composer-link-open");
    assert_eq!(vcx.opened_url().as_deref(), Some("https://old.test/"));
}

#[gpui::test]
fn open_link_never_opens_a_file_or_custom_scheme(cx: &mut TestAppContext) {
    for url in [
        "file:///etc/passwd",
        "myapp://run?x=1",
        "javascript:alert(1)",
    ] {
        let (_v, vcx) = with_span(cx, url, Some("docs"), "docs");
        assert!(drawn(vcx, "composer-link-card"), "{url}");
        click(vcx, "composer-link-open");
        assert_eq!(vcx.opened_url(), None, "{url} is refused");
    }
}

#[gpui::test]
fn changing_only_the_url_of_a_bare_link_shows_the_new_url_without_a_label(cx: &mut TestAppContext) {
    let (v, vcx) = with_span(cx, "https://old.test", None, "https://old.test");
    click(vcx, "composer-link-edit");
    assert_eq!(field(&v, vcx, false), "https://old.test");
    let url = v.read_with(vcx, |c, _| c.link_editor_url().unwrap());
    vcx.update(|_, cx| url.update(cx, |i, cx| i.set_text("new.test", cx)));
    vcx.simulate_keystrokes("enter");
    assert_eq!(text(&v, vcx), "see https://new.test now");
    assert_eq!(
        spans(&v, vcx),
        [ComposedSpan {
            range: 4..20,
            inline: link("https://new.test", None),
        }]
    );
}

#[gpui::test]
fn pasting_a_url_over_a_bare_link_shows_the_new_url_without_a_label(cx: &mut TestAppContext) {
    let (v, vcx) = with_span(cx, "https://old.test", None, "https://old.test");
    select(&v, vcx, 8..11);
    vcx.write_to_clipboard(gpui::ClipboardItem::new_string("https://new.test".into()));
    vcx.dispatch_action(Paste);
    assert_eq!(text(&v, vcx), "see https://new.test now");
    assert_eq!(spans(&v, vcx)[0].inline, link("https://new.test", None));
}

/// "hi @alice there" with the mention on 3..9.
fn with_mention(cx: &mut TestAppContext) -> (View, &mut VisualTestContext) {
    let (v, vcx) = setup(cx);
    vcx.simulate_input("hi @alice there");
    let input = v.read_with(vcx, |c, _| c.input().clone());
    vcx.update(|_, cx| {
        input.update(cx, |i, cx| {
            i.insert_span(
                3..9,
                "@alice",
                Inline::User {
                    id: uid("U1"),
                    label: None,
                },
                cx,
            )
        })
    });
    vcx.run_until_parked();
    (v, vcx)
}

fn has_link(v: &View, vcx: &mut VisualTestContext) -> bool {
    spans(v, vcx)
        .iter()
        .any(|s| matches!(s.inline, Inline::Link { .. }))
}

#[gpui::test]
fn pasting_a_url_over_a_selection_starting_in_a_mention_takes_it_whole(cx: &mut TestAppContext) {
    let (v, vcx) = with_mention(cx);
    // A mention is atomic: a selection that starts inside it snaps to take it whole, so
    // the link covers the mention and the words after it, and no text is dropped.
    select(&v, vcx, 6..15);
    assert_eq!(sel(&v, vcx), 3..15);
    vcx.write_to_clipboard(gpui::ClipboardItem::new_string("https://a.test".into()));
    vcx.dispatch_action(Paste);
    assert_eq!(text(&v, vcx), "hi @alice there");
    assert!(has_link(&v, vcx));
}

#[gpui::test]
fn saving_over_a_selection_starting_in_a_mention_drops_no_text(cx: &mut TestAppContext) {
    let (v, vcx) = with_mention(cx);
    let before = text(&v, vcx);
    // The selection snaps to the whole mention (it is atomic), so it cuts nothing.
    select(&v, vcx, 6..15);
    assert_eq!(sel(&v, vcx), 3..15);
    vcx.dispatch_action(Link);
    vcx.simulate_input("example.com");
    vcx.simulate_keystrokes("enter");
    assert_eq!(text(&v, vcx), before, "no text was dropped");
    assert!(!v.read_with(vcx, |c, _| c.link_prompt_open()));
}

#[gpui::test]
fn tab_from_the_input_reaches_the_card_and_shift_tab_returns(cx: &mut TestAppContext) {
    let (v, vcx) = with_link(cx);
    assert!(drawn(vcx, "composer-link-card"));
    vcx.simulate_keystrokes("tab");
    vcx.run_until_parked();
    assert!(
        drawn(vcx, "composer-link-card"),
        "the card stays while it has focus"
    );
    assert_eq!(focus_in(&v, vcx), "other");
    vcx.simulate_keystrokes("shift-tab");
    vcx.run_until_parked();
    assert_eq!(focus_in(&v, vcx), "input");
    assert!(drawn(vcx, "composer-link-card"));
}

#[gpui::test]
fn the_first_card_button_is_edit(cx: &mut TestAppContext) {
    let (v, vcx) = with_link(cx);
    vcx.simulate_keystrokes("tab enter");
    vcx.run_until_parked();
    assert!(
        v.read_with(vcx, |c, _| c.link_prompt_open()),
        "Enter on Edit"
    );
    assert!(v.read_with(vcx, |c, _| c.link_editor_editing_existing()));
}

#[gpui::test]
fn tab_walks_the_card_buttons_and_leaves_to_the_input(cx: &mut TestAppContext) {
    let (v, vcx) = with_link(cx);
    // Edit, Copy, Remove, Open, then back to the message input.
    vcx.simulate_keystrokes("tab tab tab tab");
    assert_eq!(focus_in(&v, vcx), "other");
    vcx.simulate_keystrokes("tab");
    vcx.run_until_parked();
    assert_eq!(focus_in(&v, vcx), "input");
}

#[gpui::test]
fn escape_in_the_card_hides_it_and_refocuses_the_input(cx: &mut TestAppContext) {
    let (v, vcx) = with_link(cx);
    vcx.simulate_keystrokes("tab escape");
    vcx.run_until_parked();
    assert!(!drawn(vcx, "composer-link-card"));
    assert_eq!(focus_in(&v, vcx), "input");
}

#[gpui::test]
fn the_editor_fields_have_accessible_names(cx: &mut TestAppContext) {
    let (v, vcx) = open_on_docs(cx);
    let (t, u) = v.read_with(vcx, |c, _| {
        (c.link_editor_text().unwrap(), c.link_editor_url().unwrap())
    });
    let names = vcx.update(|_, cx| {
        (
            t.read(cx).aria_label().map(|s| s.to_string()),
            u.read(cx).aria_label().map(|s| s.to_string()),
        )
    });
    assert_eq!(names.0.as_deref(), Some("Text"));
    assert_eq!(names.1.as_deref(), Some("URL"));
}

#[gpui::test]
fn the_card_shows_again_when_the_caret_moves_within_the_same_link(cx: &mut TestAppContext) {
    let (v, vcx) = setup(cx);
    let t = domain::ComposedText {
        text: "see docs".into(),
        spans: vec![ComposedSpan {
            range: 4..8,
            inline: link("https://old.test", Some("docs")),
        }],
    };
    vcx.update(|_, cx| v.update(cx, |c, cx| c.set_composed(&t, cx)));
    vcx.run_until_parked();
    // Set by code, caret at the link end: the card stays hidden until the caret moves.
    assert!(!drawn(vcx, "composer-link-card"));
    select(&v, vcx, 4..4);
    assert!(
        drawn(vcx, "composer-link-card"),
        "caret moved to the link start"
    );
    select(&v, vcx, 0..0);
    assert!(!drawn(vcx, "composer-link-card"));
    select(&v, vcx, 8..8);
    assert!(
        drawn(vcx, "composer-link-card"),
        "caret back on the link end"
    );
}

#[gpui::test]
fn a_caret_moved_with_the_text_in_one_step_still_shows_the_card_on_the_next_move(
    cx: &mut TestAppContext,
) {
    let (v, vcx) = setup(cx);
    let t = domain::ComposedText {
        text: "see docs".into(),
        spans: vec![ComposedSpan {
            range: 4..8,
            inline: link("https://old.test", Some("docs")),
        }],
    };
    let input = v.read_with(vcx, |c, _| c.input().clone());
    vcx.update(|_, cx| {
        v.update(cx, |c, cx| c.set_composed(&t, cx));
        input.update(cx, |i, cx| i.select(4..4, cx));
    });
    vcx.run_until_parked();
    select(&v, vcx, 6..6);
    assert!(
        drawn(vcx, "composer-link-card"),
        "caret moved inside the link"
    );
}
