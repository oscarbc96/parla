//! Small PDFs for tests, shared with the desktop viewer's tests.

/// A PDF of `pages` pages (612 x 792), each saying "Hello page N" near the top
/// and, on the first, carrying a web link and a JavaScript link.
pub fn sample(pages: usize) -> Vec<u8> {
    let mut objects: Vec<String> = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        String::new(),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".into(),
        "<< /Type /Annot /Subtype /Link /Rect [72 600 272 640] /A << /S /URI /URI (https://example.com/a) >> >>".into(),
        "<< /Type /Annot /Subtype /Link /Rect [72 500 272 540] /A << /S /JavaScript /JS (app.alert(1)) >> >>".into(),
    ];
    let mut kids = String::new();
    for n in 0..pages {
        let text = format!("BT /F1 24 Tf 72 720 Td (Hello page {}) Tj ET", n + 1);
        let content = objects.len() + 1;
        objects.push(format!(
            "<< /Length {} >>\nstream\n{text}\nendstream",
            text.len()
        ));
        let page = objects.len() + 1;
        let annots = if n == 0 { "/Annots [4 0 R 5 0 R]" } else { "" };
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >> /Contents {content} 0 R {annots} >>"
        ));
        kids.push_str(&format!("{page} 0 R "));
    }
    objects[1] = format!("<< /Type /Pages /Kids [{kids}] /Count {pages} >>");
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).into_bytes());
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).into_bytes());
    for o in offsets {
        out.extend(format!("{o:010} 00000 n \n").into_bytes());
    }
    out.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF",
            objects.len() + 1
        )
        .into_bytes(),
    );
    out
}
