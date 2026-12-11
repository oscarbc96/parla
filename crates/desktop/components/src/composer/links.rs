//! GPUI-free logic of the composer link UI: clipboard URLs, the link form, saving and
//! paste-to-link. Everything works on byte ranges of the composer text and its spans.

use domain::{ComposedSpan, Inline};
use std::ops::Range;
use std::sync::Arc;

/// `https://` is assumed for a bare address; only web and mail links are accepted.
pub fn normalize_url(raw: &str) -> Option<String> {
    let u = raw.trim();
    if u.is_empty() || u.contains(char::is_whitespace) {
        return None;
    }
    let lower = u.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return (u.split_once("://").is_some_and(|(_, h)| !h.is_empty())).then(|| u.to_string());
    }
    if let Some(rest) = lower.strip_prefix("mailto:") {
        return (!rest.is_empty()).then(|| u.to_string());
    }
    // `host:8080/path` is an address; any other `scheme:` is refused.
    let scheme_like = u.split_once(':').is_some_and(|(_, after)| {
        !after.starts_with(|c: char| c.is_ascii_digit()) || u.contains("://")
    });
    (!scheme_like).then(|| format!("https://{u}"))
}

/// The clipboard as a link target: one token with an explicit `http`, `https` or `mailto`
/// scheme, or starting with `www.`. Returns the normalized URL.
pub fn clipboard_url(s: &str) -> Option<String> {
    let t = s.trim();
    let lower = t.to_ascii_lowercase();
    let explicit = lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:");
    let www = lower.starts_with("www.") && lower.len() > "www.".len();
    (explicit || www).then(|| normalize_url(t)).flatten()
}

/// Why a link form cannot be saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkError {
    Empty,
    Invalid,
}

/// The URL to store, or why it is refused.
pub fn validate(url: &str) -> Result<String, LinkError> {
    if url.trim().is_empty() {
        return Err(LinkError::Empty);
    }
    normalize_url(url).ok_or(LinkError::Invalid)
}

/// A link span found at a selection.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkAt {
    /// Index into the span slice.
    pub index: usize,
    pub range: Range<usize>,
    pub url: Arc<str>,
    pub label: Option<Arc<str>>,
}

fn link_of(spans: &[ComposedSpan], index: usize) -> Option<LinkAt> {
    let s = spans.get(index)?;
    match &s.inline {
        Inline::Link { url, label, .. } => Some(LinkAt {
            index,
            range: s.range.clone(),
            url: url.clone(),
            label: label.clone(),
        }),
        _ => None,
    }
}

/// The link span the selection is in. A caret: a link it is inside of, else one ending at
/// it, else one starting at it. A selection: the link containing all of it.
pub fn link_at(spans: &[ComposedSpan], sel: Range<usize>) -> Option<LinkAt> {
    let links = || (0..spans.len()).filter_map(|i| link_of(spans, i));
    if sel.start == sel.end {
        let c = sel.start;
        links()
            .find(|l| l.range.start < c && c < l.range.end)
            .or_else(|| links().find(|l| l.range.end == c))
            .or_else(|| links().find(|l| l.range.start == c))
    } else {
        links().find(|l| l.range.start <= sel.start && sel.end <= l.range.end)
    }
}

/// The two fields of the link popover.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LinkForm {
    pub text: String,
    pub url: String,
}

/// Selection clamped to `text`: out of range or off a char boundary goes to the end.
fn clamp(text: &str, sel: Range<usize>) -> Range<usize> {
    let ok = |i: usize| i <= text.len() && text.is_char_boundary(i);
    let (a, b) = (sel.start.min(sel.end), sel.start.max(sel.end));
    let fix = |i: usize| if ok(i) { i } else { text.len() };
    let (a, b) = (fix(a), fix(b));
    a.min(b)..a.max(b)
}

/// The form to show for `sel`, and the range an edit replaces. On a link: its shown text,
/// URL and range. Otherwise the selected text, no URL, the selection.
pub fn form_for(text: &str, spans: &[ComposedSpan], sel: Range<usize>) -> (LinkForm, Range<usize>) {
    let sel = clamp(text, sel);
    if let Some(l) = link_at(spans, sel.clone())
        && let Some(shown) = text.get(l.range.clone())
    {
        return (
            LinkForm {
                text: shown.to_string(),
                url: l.url.to_string(),
            },
            l.range,
        );
    }
    (
        LinkForm {
            text: text[sel.clone()].to_string(),
            url: String::new(),
        },
        sel,
    )
}

/// A link to put in the composer: replace `range` by `label` as one `inline` span.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkEdit {
    pub range: Range<usize>,
    pub label: String,
    pub inline: Inline,
}

fn link_edit(range: Range<usize>, label: &str, url: String, keep_label: bool) -> LinkEdit {
    let label_field = keep_label.then(|| Arc::<str>::from(label));
    LinkEdit {
        range,
        label: label.to_string(),
        inline: Inline::Link {
            url: url.into(),
            label: label_field,
            style: Default::default(),
        },
    }
}

/// Whether `range` can be the target of an edit: inside `text`, on char boundaries, and no
/// span is cut by it (a span the range overlaps lies wholly inside it; a caret is not
/// inside a span). Anything else would let the buffer widen the edit and drop text.
pub fn target_ok(text: &str, spans: &[ComposedSpan], range: Range<usize>) -> bool {
    let ok = |i: usize| i <= text.len() && text.is_char_boundary(i);
    if range.start > range.end || !ok(range.start) || !ok(range.end) {
        return false;
    }
    spans.iter().all(|s| {
        let overlaps = if range.is_empty() {
            s.range.start < range.start && range.start < s.range.end
        } else {
            s.range.start < range.end && range.start < s.range.end
        };
        !overlaps || (range.start <= s.range.start && s.range.end <= range.end)
    })
}

/// A bare link shows its own URL: no label field, and its text is the URL.
fn is_bare(prior: &LinkAt, shown: &str) -> bool {
    prior.label.is_none() && shown == &*prior.url
}

/// Validates the form into an edit over `target`. Blank text shows the URL itself. Over
/// `prior` (the link being edited) that shows its own URL, an unchanged text follows the new
/// URL, so a bare link stays bare.
pub fn save(
    form: &LinkForm,
    target: Range<usize>,
    prior: Option<&LinkAt>,
) -> Result<LinkEdit, LinkError> {
    let url = validate(&form.url)?;
    let follows_url = prior.is_some_and(|p| is_bare(p, form.text.trim()));
    if form.text.trim().is_empty() || follows_url || form.text == url {
        let label = url.clone();
        return Ok(link_edit(target, &label, url, false));
    }
    Ok(link_edit(target, &form.text, url, true))
}

/// A URL pasted over selected text links that text. Over an existing link it replaces the
/// URL and keeps the text. `None` for a caret, a non-URL clipboard, a selection that is
/// itself a URL (a normal paste then replaces it), or one that cuts into a span without
/// being inside a link (a normal paste then applies).
pub fn paste_link(
    text: &str,
    spans: &[ComposedSpan],
    sel: Range<usize>,
    clip: &str,
) -> Option<LinkEdit> {
    if sel.start == sel.end || sel.end > text.len() || sel.start > text.len() {
        return None;
    }
    let sel = clamp(text, sel);
    let url = clipboard_url(clip)?;
    let selected = text.get(sel.clone())?;
    if selected.trim().is_empty() {
        return None;
    }
    // Checked before the URL test: a selection inside a link snaps to the whole link,
    // and a bare link's text is its URL.
    if let Some(l) = link_at(spans, sel.clone()) {
        let shown = text.get(l.range.clone())?;
        if is_bare(&l, shown) {
            let shown = url.clone();
            return Some(link_edit(l.range, &shown, url, false));
        }
        return Some(link_edit(l.range, shown, url, true));
    }
    if clipboard_url(selected).is_some() {
        return None;
    }
    if !target_ok(text, spans, sel.clone()) {
        return None;
    }
    Some(link_edit(sel, selected, url, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(range: Range<usize>, url: &str, label: Option<&str>) -> ComposedSpan {
        ComposedSpan {
            range,
            inline: Inline::Link {
                url: url.into(),
                label: label.map(Into::into),
                style: Default::default(),
            },
        }
    }

    fn mention(range: Range<usize>) -> ComposedSpan {
        ComposedSpan {
            range,
            inline: Inline::Broadcast(domain::Broadcast::Here),
        }
    }

    #[test]
    fn normalize_url_unchanged() {
        assert_eq!(
            normalize_url("example.com").as_deref(),
            Some("https://example.com")
        );
        assert_eq!(
            normalize_url("host:8080/p").as_deref(),
            Some("https://host:8080/p")
        );
        assert_eq!(normalize_url("http://a.b").as_deref(), Some("http://a.b"));
        assert_eq!(
            normalize_url("mailto:a@b.c").as_deref(),
            Some("mailto:a@b.c")
        );
        assert_eq!(normalize_url("javascript:alert(1)"), None);
        assert_eq!(normalize_url("a b"), None);
        assert_eq!(normalize_url("https://"), None);
        assert_eq!(normalize_url("mailto:"), None);
    }

    #[test]
    fn clipboard_url_accepts_one_explicit_token() {
        assert_eq!(
            clipboard_url("https://a.test/x").as_deref(),
            Some("https://a.test/x")
        );
        assert_eq!(
            clipboard_url("  http://a.test \n").as_deref(),
            Some("http://a.test")
        );
        assert_eq!(
            clipboard_url("HTTPS://A.test").as_deref(),
            Some("HTTPS://A.test")
        );
        assert_eq!(
            clipboard_url("mailto:me@a.test").as_deref(),
            Some("mailto:me@a.test")
        );
        assert_eq!(
            clipboard_url("www.a.test/p").as_deref(),
            Some("https://www.a.test/p")
        );
    }

    #[test]
    fn clipboard_url_refuses_the_rest() {
        for s in [
            "",
            "   ",
            "hello",
            "foo.com",
            "see https://a.test",
            "https://a.test https://b.test",
            "javascript:alert(1)",
            "ftp://a.test",
            "file:///etc/passwd",
            "www.",
            "https://",
        ] {
            assert_eq!(clipboard_url(s), None, "{s:?}");
        }
    }

    #[test]
    fn validate_reports_empty_and_invalid() {
        assert_eq!(validate(""), Err(LinkError::Empty));
        assert_eq!(validate("  \t"), Err(LinkError::Empty));
        assert_eq!(validate("javascript:x"), Err(LinkError::Invalid));
        assert_eq!(validate("a b"), Err(LinkError::Invalid));
        assert_eq!(validate(" a.test ").as_deref(), Ok("https://a.test"));
    }

    #[test]
    fn link_at_caret_inside_edges_and_misses() {
        // "ab cd ef": link on "cd" (3..5)
        let spans = vec![mention(0..2), link(3..5, "https://a.test", None)];
        let at = |c: usize| link_at(&spans, c..c).map(|l| l.index);
        assert_eq!(at(4), Some(1));
        assert_eq!(at(3), Some(1), "start edge");
        assert_eq!(at(5), Some(1), "end edge");
        assert_eq!(at(2), None);
        assert_eq!(at(6), None);
        assert_eq!(at(1), None, "inside a non-link span");
    }

    #[test]
    fn link_at_caret_between_adjacent_links_prefers_the_one_ending_there() {
        let spans = vec![
            link(0..2, "https://a.test", None),
            link(2..4, "https://b.test", None),
        ];
        assert_eq!(link_at(&spans, 2..2).unwrap().index, 0);
        assert_eq!(link_at(&spans, 1..1).unwrap().index, 0);
        assert_eq!(link_at(&spans, 3..3).unwrap().index, 1);
        assert_eq!(link_at(&spans, 4..4).unwrap().index, 1);
    }

    #[test]
    fn link_at_selection_must_be_contained() {
        let spans = vec![link(3..9, "https://a.test", Some("label"))];
        let l = link_at(&spans, 4..7).unwrap();
        assert_eq!((l.index, l.range.clone()), (0, 3..9));
        assert_eq!(&*l.url, "https://a.test");
        assert_eq!(l.label.as_deref(), Some("label"));
        assert!(link_at(&spans, 3..9).is_some());
        assert!(link_at(&spans, 2..5).is_none(), "spans link and text");
        assert!(link_at(&spans, 8..12).is_none());
    }

    #[test]
    fn form_for_caret_and_selection_without_link() {
        let (f, r) = form_for("hello world", &[], 6..6);
        assert_eq!((f, r), (LinkForm::default(), 6..6));
        let (f, r) = form_for("hello world", &[], 6..11);
        assert_eq!(f.text, "world");
        assert_eq!(f.url, "");
        assert_eq!(r, 6..11);
    }

    #[test]
    fn form_for_existing_link_uses_shown_text_and_range() {
        let text = "see the docs now";
        let spans = vec![link(4..12, "https://d.test", Some("the docs"))];
        let (f, r) = form_for(text, &spans, 6..6);
        assert_eq!(
            f,
            LinkForm {
                text: "the docs".into(),
                url: "https://d.test".into()
            }
        );
        assert_eq!(r, 4..12);
        // a selection inside the link too
        let (f, r) = form_for(text, &spans, 5..8);
        assert_eq!((f.text.as_str(), r), ("the docs", 4..12));
    }

    #[test]
    #[allow(clippy::reversed_empty_ranges)]
    fn form_for_clamps_bad_ranges() {
        let (f, r) = form_for("abc", &[], 1..99);
        assert_eq!((f.text.as_str(), r), ("bc", 1..3));
        // "é" is 2 bytes: offset 1 is not a boundary
        let (f, r) = form_for("é!", &[], 1..3);
        assert_eq!(r, 3..3);
        assert_eq!(f.text, "");
        let (_, r) = form_for("abc", &[], 2..1);
        assert_eq!(r, 1..2, "reversed range is ordered");
    }

    #[test]
    fn form_for_unicode_selection() {
        let text = "héllo wörld";
        let start = text.find('w').unwrap();
        let (f, r) = form_for(text, &[], start..text.len());
        assert_eq!(f.text, "wörld");
        assert_eq!(r, start..text.len());
    }

    #[test]
    fn save_with_text_labels_the_link() {
        let form = LinkForm {
            text: "the docs".into(),
            url: "d.test/x".into(),
        };
        let e = save(&form, 4..12, None).unwrap();
        assert_eq!(e.range, 4..12);
        assert_eq!(e.label, "the docs");
        assert_eq!(
            e.inline,
            Inline::Link {
                url: "https://d.test/x".into(),
                label: Some("the docs".into()),
                style: Default::default()
            }
        );
    }

    #[test]
    fn save_blank_text_shows_the_url() {
        let form = LinkForm {
            text: "  ".into(),
            url: "d.test".into(),
        };
        let e = save(&form, 0..0, None).unwrap();
        assert_eq!(e.label, "https://d.test");
        assert_eq!(
            e.inline,
            Inline::Link {
                url: "https://d.test".into(),
                label: None,
                style: Default::default()
            }
        );
    }

    #[test]
    fn save_refuses_bad_urls() {
        let f = |url: &str| LinkForm {
            text: "x".into(),
            url: url.into(),
        };
        assert_eq!(save(&f(""), 0..1, None), Err(LinkError::Empty));
        assert_eq!(
            save(&f("javascript:alert(1)"), 0..1, None),
            Err(LinkError::Invalid)
        );
        assert_eq!(save(&f("a b"), 0..1, None), Err(LinkError::Invalid));
    }

    #[test]
    fn paste_link_links_the_selection() {
        let e = paste_link("see the docs", &[], 4..12, "https://d.test").unwrap();
        assert_eq!(e.range, 4..12);
        assert_eq!(e.label, "the docs");
        assert_eq!(
            e.inline,
            Inline::Link {
                url: "https://d.test".into(),
                label: Some("the docs".into()),
                style: Default::default()
            }
        );
        let e = paste_link("ünï", &[], 0..3, "www.d.test").unwrap();
        assert_eq!(e.label, "ün");
    }

    #[test]
    fn paste_link_declines_when_a_normal_paste_applies() {
        assert!(
            paste_link("abc", &[], 1..1, "https://d.test").is_none(),
            "caret"
        );
        assert!(paste_link("abc", &[], 0..3, "hello").is_none(), "not a url");
        assert!(paste_link("abc", &[], 0..3, "javascript:x").is_none());
        assert!(
            paste_link("https://a.test", &[], 0..14, "https://b.test").is_none(),
            "selection is a url"
        );
        assert!(
            paste_link("a  b", &[], 1..3, "https://b.test").is_none(),
            "blank selection"
        );
        assert!(
            paste_link("abc", &[], 0..9, "https://b.test").is_none(),
            "out of range"
        );
    }

    #[test]
    fn paste_link_over_a_link_replaces_its_url_and_keeps_text() {
        let text = "see the docs";
        let spans = vec![link(4..12, "https://old.test", Some("the docs"))];
        let e = paste_link(text, &spans, 6..9, "https://new.test").unwrap();
        assert_eq!(e.range, 4..12);
        assert_eq!(e.label, "the docs");
        assert!(matches!(&e.inline, Inline::Link { url, label, .. }
            if &**url == "https://new.test" && label.as_deref() == Some("the docs")));
    }

    fn bare_link_state() -> (String, Vec<ComposedSpan>) {
        (
            "see https://old.test now".into(),
            vec![link(4..20, "https://old.test", None)],
        )
    }

    #[test]
    fn saving_a_new_url_over_a_bare_link_shows_the_new_url_without_a_label() {
        let (text, spans) = bare_link_state();
        let (form, target) = form_for(&text, &spans, 6..6);
        assert_eq!(form.text, "https://old.test");
        let prior = link_at(&spans, 6..6);
        let form = LinkForm {
            url: "https://new.test".into(),
            ..form
        };
        let e = save(&form, target, prior.as_ref()).unwrap();
        assert_eq!(e.label, "https://new.test");
        assert!(matches!(&e.inline, Inline::Link { url, label: None, .. }
            if &**url == "https://new.test"));
    }

    #[test]
    fn saving_changed_text_over_a_bare_link_labels_it() {
        let (text, spans) = bare_link_state();
        let (form, target) = form_for(&text, &spans, 6..6);
        let prior = link_at(&spans, 6..6);
        let form = LinkForm {
            text: "docs".into(),
            ..form
        };
        let e = save(&form, target, prior.as_ref()).unwrap();
        assert_eq!(e.label, "docs");
        assert!(matches!(&e.inline, Inline::Link { label: Some(l), .. } if &**l == "docs"));
    }

    #[test]
    fn paste_link_over_a_bare_link_shows_the_new_url_without_a_label() {
        let (text, spans) = bare_link_state();
        let e = paste_link(&text, &spans, 6..9, "https://new.test").unwrap();
        assert_eq!(e.range, 4..20);
        assert_eq!(e.label, "https://new.test");
        assert!(matches!(&e.inline, Inline::Link { url, label: None, .. }
            if &**url == "https://new.test"));
    }

    #[test]
    fn paste_link_declines_over_a_partly_selected_non_link_span() {
        // "hi @alice there": the mention is 3..9; the selection 6..15 cuts into it.
        let text = "hi @alice there";
        let spans = vec![mention(3..9)];
        assert!(paste_link(text, &spans, 6..15, "https://a.test").is_none());
        assert!(paste_link(text, &spans, 0..6, "https://a.test").is_none());
        // Inside the mention only.
        assert!(paste_link(text, &spans, 4..7, "https://a.test").is_none());
        // Wholly selected: the span is absorbed by the link.
        assert!(paste_link(text, &spans, 0..9, "https://a.test").is_some());
    }

    #[test]
    fn paste_link_declines_over_a_selection_leaving_a_link() {
        let text = "see the docs now";
        let spans = vec![link(4..12, "https://old.test", Some("the docs"))];
        assert!(paste_link(text, &spans, 6..14, "https://new.test").is_none());
        assert!(paste_link(text, &spans, 0..6, "https://new.test").is_none());
        assert!(paste_link(text, &spans, 6..9, "https://new.test").is_some());
    }

    #[test]
    fn target_ok_refuses_a_partial_overlap_and_a_stale_range() {
        let text = "hi @alice there";
        let spans = vec![mention(3..9)];
        assert!(target_ok(text, &spans, 0..9));
        assert!(target_ok(text, &spans, 3..9));
        assert!(target_ok(text, &spans, 9..15));
        assert!(target_ok(text, &spans, 2..2));
        assert!(!target_ok(text, &spans, 6..15));
        assert!(!target_ok(text, &spans, 5..5), "caret inside a span");
        assert!(!target_ok(text, &spans, 10..99), "out of range");
        assert!(!target_ok("é!", &[], 1..2), "off a char boundary");
    }
}
