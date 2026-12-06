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

#[tokio::test]
async fn a_call_that_never_answers_times_out() {
    let never = std::future::pending::<u8>();
    let wait = tokio::time::sleep(Duration::from_millis(20));
    assert_eq!(native_web::time::within(never, wait).await, None);
}

#[tokio::test]
async fn an_answer_in_time_wins() {
    let wait = std::future::pending::<()>();
    assert_eq!(native_web::time::within(async { 7u8 }, wait).await, Some(7));
}

#[test]
fn the_fetch_timeout_is_bounded() {
    let t = native_web::request::FETCH_TIMEOUT;
    assert!(t >= Duration::from_secs(5) && t <= Duration::from_secs(60));
}
