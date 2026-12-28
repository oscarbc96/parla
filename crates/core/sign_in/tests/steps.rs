//! How a host ends the reports of a run it cancels.

use futures::channel::mpsc::unbounded;
use sign_in::stop_steps;

#[test]
fn stopping_returns_what_was_reported_and_refuses_the_rest() {
    let (tx, mut rx) = unbounded();
    tx.unbounded_send(1).unwrap();
    tx.unbounded_send(2).unwrap();
    assert_eq!(stop_steps(&mut rx), [1, 2]);
    assert!(tx.is_closed());
    assert!(tx.unbounded_send(3).is_err());
    assert!(stop_steps(&mut rx).is_empty());
}

/// Whatever the timing, a step is either returned or refused, never lost.
#[test]
fn a_step_sent_while_stopping_is_returned_or_refused() {
    for _ in 0..200 {
        let (tx, mut rx) = unbounded();
        let sender = std::thread::spawn(move || {
            (0..50)
                .filter(|n| tx.unbounded_send(*n).is_ok())
                .collect::<Vec<i32>>()
        });
        let taken = stop_steps(&mut rx);
        assert_eq!(taken, sender.join().unwrap());
    }
}
