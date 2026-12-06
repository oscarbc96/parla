//! Timer arithmetic for `setTimeout`.

use std::time::Duration;

/// `after` in milliseconds for `setTimeout`, rounded up (a wait is never
/// shortened) and capped at what a browser accepts (a signed 32-bit number).
pub fn timer_ms(after: Duration) -> u32 {
    let ms = after.as_millis() + u128::from(!after.subsec_nanos().is_multiple_of(1_000_000));
    u32::try_from(ms.min(i32::MAX as u128)).unwrap_or(i32::MAX as u32)
}

/// `work`'s output, or `None` when `timer` finishes first (the browser's
/// `fetch` has no timeout of its own).
pub async fn within<T>(
    work: impl std::future::Future<Output = T>,
    timer: impl std::future::Future<Output = ()>,
) -> Option<T> {
    futures::pin_mut!(work, timer);
    match futures::future::select(work, timer).await {
        futures::future::Either::Left((v, _)) => Some(v),
        futures::future::Either::Right(_) => None,
    }
}
