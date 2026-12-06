use std::time::Duration;

use native_web::timer_ms;

#[test]
fn a_wait_is_never_shortened() {
    assert_eq!(timer_ms(Duration::from_millis(1500)), 1500);
    assert_eq!(timer_ms(Duration::from_micros(1)), 1);
    assert_eq!(timer_ms(Duration::ZERO), 0);
}

#[test]
fn a_huge_wait_fits_the_browsers_timer() {
    assert_eq!(timer_ms(Duration::from_secs(u64::MAX / 2)), i32::MAX as u32);
}
