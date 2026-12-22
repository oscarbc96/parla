//! The PDF engine, on small PDFs built here.

#[path = "support/pdf_fixture.rs"]
mod pdf_fixture;

use pdf_fixture::sample;

use media::pdf::{PageCache, PdfDoc, PdfError, PdfLayout, PdfPoint, selected_text};

#[test]
fn every_page_is_counted_sized_and_rendered() {
    let doc = PdfDoc::open(sample(100)).unwrap();
    assert_eq!(doc.page_count(), 100);
    assert_eq!(doc.page_size(99), (612.0, 792.0));
    let page = doc.render(99, 1.0).unwrap();
    let size = page.size(0);
    assert_eq!((size.width.0, size.height.0), (612, 792));
    let bytes = page.as_bytes(0).unwrap();
    assert_eq!(&bytes[..4], &[255, 255, 255, 255], "white paper");
    assert!(bytes.chunks(4).any(|p| p[0] < 100), "the text is drawn");
}

#[test]
fn a_render_never_exceeds_the_pixel_cap() {
    let doc = PdfDoc::open(sample(1)).unwrap();
    let size = doc.render(0, 1000.0).unwrap().size(0);
    assert!(size.width.0 as u64 * size.height.0 as u64 <= media::pdf::PDF_PAGE_MAX_PIXELS);
}

#[test]
fn garbage_is_refused() {
    assert_eq!(
        PdfDoc::open(b"not a pdf".to_vec()).err(),
        Some(PdfError::Invalid)
    );
}

#[test]
fn text_is_found_where_it_is_drawn_and_can_be_selected() {
    let doc = PdfDoc::open(sample(1)).unwrap();
    let text = doc.text(0);
    let all: String = text.iter().map(|g| g.text.as_str()).collect();
    assert_eq!(all, "Hello page 1");
    let h = &text[0].rect;
    // Baseline at 720 of 792, so 72 from the top.
    assert!(
        (h.x0 - 72.0).abs() < 1.0 && h.y0 < 72.0 && h.y1 > 60.0,
        "{h:?}"
    );
    let from = PdfPoint {
        page: 0,
        x: 72.0,
        y: 66.0,
    };
    let to = PdfPoint {
        page: 0,
        x: 600.0,
        y: 66.0,
    };
    assert_eq!(selected_text(|p| doc.text(p), from, to), "Hello page 1");
    let five = PdfPoint {
        page: 0,
        x: text[4].rect.x1 - 1.0,
        y: 66.0,
    };
    assert_eq!(selected_text(|p| doc.text(p), five, from), "Hello");
    let all = selected_text(|p| doc.text(p), PdfPoint::START, PdfPoint::end_of(0));
    assert_eq!(all, "Hello page 1");
}

#[test]
fn only_web_and_mail_links_are_offered() {
    let doc = PdfDoc::open(sample(1)).unwrap();
    let links = doc.links(0);
    assert_eq!(links.len(), 1, "a script is not a link");
    assert_eq!(links[0].url, "https://example.com/a");
    assert!(links[0].rect.contains(100.0, 792.0 - 620.0));
}

#[test]
fn layout_shows_only_the_pages_in_view_and_names_the_current_one() {
    let sizes = vec![(612.0, 792.0); 100];
    let l = PdfLayout::new(&sizes, 1.0, 10.0);
    assert_eq!(l.page_top(1), 10.0 + 792.0 + 10.0);
    assert_eq!(l.height(), 10.0 + 100.0 * 802.0);
    assert_eq!(l.visible(0.0, 600.0), 0..1);
    assert_eq!(l.visible(802.0 * 50.0, 900.0), 50..52);
    assert_eq!(l.current(802.0 * 50.0, 900.0), 50);
    assert_eq!(l.current(l.height(), 900.0), 99);
}

#[test]
fn the_page_cache_stays_within_its_budget() {
    let doc = PdfDoc::open(sample(20)).unwrap();
    let one = 612 * 792 * 4;
    let mut cache = PageCache::new(one * 3);
    for p in 0..20 {
        cache.insert(p, 1.0, doc.render(p, 1.0).unwrap());
        assert!(cache.bytes() <= one * 3);
    }
    assert!(cache.get(19, 1.0).is_some());
    assert!(cache.get(0, 1.0).is_none(), "the oldest went");
    assert!(
        cache.get(19, 2.0).is_none(),
        "another zoom is another picture"
    );
}
