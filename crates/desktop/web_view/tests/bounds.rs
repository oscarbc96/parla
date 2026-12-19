use web_view::Bounds;

#[test]
fn logical_conversion_keeps_values() {
    let ((x, y), (w, h)) = Bounds::new(1.5, 2.0, 300.0, 200.0).to_logical();
    assert_eq!((x, y, w, h), (1.5, 2.0, 300.0, 200.0));
}

#[test]
fn negative_size_clamps_to_zero() {
    let (_, (w, h)) = Bounds::new(0.0, 0.0, -4.0, -1.0).to_logical();
    assert_eq!((w, h), (0.0, 0.0));
}
