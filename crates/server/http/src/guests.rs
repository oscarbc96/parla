//! Guest sockets and the code-guess lockout (spec 8.6.7, protocol 9.5.2).
//! The relay carries the media; this is the small server-pushed socket a
//! waiting guest holds while a member decides. Everything lives in memory,
//! the queues are bounded, and nothing runs on a timer: a guest's deadline is
//! the scheduler job that denies it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use protocol::CallGuestFrame;
use serde_json::Value;
use tokio::sync::{mpsc, watch};

/// Frames one guest socket may fall behind by.
pub const QUEUE: usize = 32;
/// Guest sockets kept at once (a bound on memory).
pub const MAX_SOCKETS: usize = 4096;
/// Guest sockets one organisation may hold at once.
pub const MAX_ORG_SOCKETS: usize = 256;
/// Addresses whose failed code guesses are kept, all organisations.
pub const MAX_ATTEMPTS: usize = 10_000;
/// Failed code guesses after which an address is locked out of one
/// organisation's guest entry.
pub const MAX_FAILED: u32 = 20;
/// The window failed guesses are counted in, microseconds.
pub const WINDOW_US: u64 = 600_000_000;
/// How long a locked address stays locked, microseconds: the window. A
/// 128-bit code is not guessed at 20 tries per ten minutes, and a shared
/// office address is not shut out of every organisation for a day.
pub const LOCKOUT_US: u64 = WINDOW_US;

type Key = (String, String, String);

struct Conn {
    token: u64,
    ws: String,
    tx: mpsc::Sender<Value>,
    close: watch::Sender<Option<u16>>,
}

/// The receiving side of a registered guest socket.
pub struct GuestSocket {
    pub token: u64,
    pub frames: mpsc::Receiver<Value>,
    pub close: watch::Receiver<Option<u16>>,
}

#[derive(Default)]
struct Attempts {
    /// Start of the current ten-minute window.
    window: u64,
    failed: u32,
    locked_until: u64,
}

#[derive(Default)]
struct Sockets {
    map: HashMap<Key, Conn>,
    /// Sockets per organisation; an entry goes with its last socket.
    per_org: HashMap<String, usize>,
}

/// Guest sockets and the per-organisation, per-address failed-guess lockout.
#[derive(Default)]
pub struct GuestHub {
    sockets: Mutex<Sockets>,
    /// Keyed by `(organisation, address)`.
    attempts: Mutex<HashMap<(String, String), Attempts>>,
    next: AtomicU64,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl GuestHub {
    /// Registers a socket for `guest`; an older socket of the same guest is
    /// closed. `None` when the process, or the organisation, holds as many as
    /// it may.
    pub fn register(&self, org: &str, ws: &str, call: &str, guest: &str) -> Option<GuestSocket> {
        let key = (org.to_owned(), call.to_owned(), guest.to_owned());
        let mut guard = lock(&self.sockets);
        let socks = &mut *guard;
        if let Some(old) = socks.map.remove(&key) {
            let _ = old.close.send(Some(4003));
        } else {
            let mine = socks.per_org.get(org).copied().unwrap_or(0);
            if socks.map.len() >= MAX_SOCKETS || mine >= MAX_ORG_SOCKETS {
                return None;
            }
            *socks.per_org.entry(org.to_owned()).or_default() += 1;
        }
        let map = &mut socks.map;
        let (tx, frames) = mpsc::channel(QUEUE);
        let (close, signal) = watch::channel(None);
        let token = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        map.insert(
            key,
            Conn {
                token,
                ws: ws.to_owned(),
                tx,
                close,
            },
        );
        Some(GuestSocket {
            token,
            frames,
            close: signal,
        })
    }

    pub fn unregister(&self, org: &str, call: &str, guest: &str, token: u64) {
        let key = (org.to_owned(), call.to_owned(), guest.to_owned());
        let mut guard = lock(&self.sockets);
        let socks = &mut *guard;
        if socks.map.get(&key).is_some_and(|c| c.token == token) {
            socks.map.remove(&key);
            if let Some(n) = socks.per_org.get_mut(org) {
                *n = n.saturating_sub(1);
                if *n == 0 {
                    socks.per_org.remove(org);
                }
            }
        }
    }

    /// Queues one frame for a guest. `false` when it has no socket or its
    /// queue is full.
    pub fn send(&self, org: &str, call: &str, guest: &str, frame: Value) -> bool {
        let key = (org.to_owned(), call.to_owned(), guest.to_owned());
        let socks = lock(&self.sockets);
        let map = &socks.map;
        match map.get(&key) {
            Some(c) => c.tx.try_send(frame).is_ok(),
            None => false,
        }
    }

    /// Queues one frame for every guest socket of a call.
    pub fn send_to_call(&self, org: &str, call: &str, frame: Value) {
        let socks = lock(&self.sockets);
        let map = &socks.map;
        for ((o, c, _), conn) in map.iter() {
            if o == org && c == call {
                let _ = conn.tx.try_send(frame.clone());
            }
        }
    }

    /// Tells a guest it was admitted (the frame carries fresh tickets).
    pub fn admitted(&self, org: &str, call: &str, guest: &str, frame: Value) {
        self.send(org, call, guest, frame);
    }

    /// Tells a waiting guest it was denied, then closes its socket.
    pub fn denied(&self, org: &str, call: &str, guest: &str) {
        self.send(
            org,
            call,
            guest,
            frame(&CallGuestFrame::Denied {
                call: call.to_owned(),
                guest: guest.to_owned(),
            }),
        );
        self.close(org, call, guest, 4003);
    }

    /// Tells a guest it was removed, then closes its socket.
    pub fn removed(&self, org: &str, call: &str, guest: &str) {
        self.send(
            org,
            call,
            guest,
            frame(&CallGuestFrame::Removed {
                call: call.to_owned(),
                guest: guest.to_owned(),
            }),
        );
        self.close(org, call, guest, 4023);
    }

    /// Tells every guest of a call the call ended, then closes them.
    pub fn ended(&self, org: &str, call: &str) {
        let socks = lock(&self.sockets);
        let map = &socks.map;
        for ((o, c, guest), conn) in map.iter() {
            if o == org && c == call {
                let _ = conn.tx.try_send(frame(&CallGuestFrame::Ended {
                    call: call.to_owned(),
                    guest: guest.clone(),
                }));
                let _ = conn.close.send(Some(4023));
            }
        }
    }

    /// Closes the guest sockets whose call `is_live` says is gone: a
    /// conversation or workspace that went away without a `call_ended`.
    /// `is_live` may read the store: it is asked with nothing locked.
    pub fn retain_live(&self, org: &str, is_live: impl Fn(&str) -> bool) {
        for call in self.calls(org) {
            if !is_live(&call) {
                self.ended(org, &call);
            }
        }
    }

    /// The calls of `org` with a guest socket.
    fn calls(&self, org: &str) -> std::collections::BTreeSet<String> {
        let socks = lock(&self.sockets);
        let of_org = socks.map.keys().filter(|(o, _, _)| o == org);
        of_org.map(|(_, c, _)| c.clone()).collect()
    }

    /// A workspace is going away: every guest socket of it ends.
    pub fn end_workspace(&self, org: &str, ws: &str) {
        let socks = lock(&self.sockets);
        let map = &socks.map;
        for ((o, c, guest), conn) in map.iter() {
            if o == org && conn.ws == ws {
                let _ = conn.tx.try_send(frame(&CallGuestFrame::Ended {
                    call: c.clone(),
                    guest: guest.clone(),
                }));
                let _ = conn.close.send(Some(4023));
            }
        }
    }

    /// The server is going away: every guest socket closes.
    pub fn end_all(&self) {
        let socks = lock(&self.sockets);
        let map = &socks.map;
        for conn in map.values() {
            let _ = conn.close.send(Some(4023));
        }
    }

    fn close(&self, org: &str, call: &str, guest: &str, code: u16) {
        let key = (org.to_owned(), call.to_owned(), guest.to_owned());
        let socks = lock(&self.sockets);
        let map = &socks.map;
        if let Some(c) = map.get(&key) {
            let _ = c.close.send(Some(code));
        }
    }

    // ------------------------------------------------------- code guessing

    /// The seconds an address must wait before it may present a code to
    /// this organisation again.
    pub fn locked(&self, org: &str, addr: &str, now: u64) -> Option<u64> {
        let map = lock(&self.attempts);
        let a = map.get(&(org.to_owned(), addr.to_owned()))?;
        (a.locked_until > now).then(|| retry_after(a.locked_until - now))
    }

    /// Counts one failed code guess. Returns the wait when the address is
    /// locked out by it. A full table first forgets entries whose window and
    /// lock are over, then the unlocked entry with the oldest window; it never
    /// forgets a locked address. With every entry locked, a new address is
    /// not counted (the per-address entry rate limit still holds it).
    pub fn failed(&self, org: &str, addr: &str, now: u64) -> Option<u64> {
        let mut map = lock(&self.attempts);
        let key = (org.to_owned(), addr.to_owned());
        if map.len() >= MAX_ATTEMPTS && !map.contains_key(&key) {
            map.retain(|_, a| a.locked_until > now || now.saturating_sub(a.window) <= WINDOW_US);
            if map.len() >= MAX_ATTEMPTS {
                let unlocked = map
                    .iter()
                    .filter(|(_, a)| a.locked_until <= now)
                    .min_by_key(|(_, a)| a.window)
                    .map(|(k, _)| k.clone())?;
                map.remove(&unlocked);
            }
        }
        let a = map.entry(key).or_default();
        if a.locked_until > now {
            return Some(retry_after(a.locked_until - now));
        }
        if now.saturating_sub(a.window) > WINDOW_US {
            a.window = now;
            a.failed = 0;
        }
        a.failed += 1;
        if a.failed > MAX_FAILED {
            a.locked_until = now + LOCKOUT_US;
            Some(retry_after(LOCKOUT_US))
        } else {
            None
        }
    }

    /// A code worked: the address is not accumulating guesses.
    pub fn cleared(&self, org: &str, addr: &str, now: u64) {
        let mut map = lock(&self.attempts);
        if let Some(a) = map.get_mut(&(org.to_owned(), addr.to_owned()))
            && a.locked_until <= now
        {
            a.failed = 0;
            a.window = now;
        }
    }
}

fn retry_after(us: u64) -> u64 {
    us.div_ceil(1_000_000).max(1)
}

/// One guest frame as the JSON the socket carries.
pub fn frame(f: &CallGuestFrame) -> Value {
    serde_json::to_value(f).unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: u64 = 1_000_000_000;

    fn lock_out(h: &GuestHub, org: &str, addr: &str, now: u64) -> Option<u64> {
        let mut out = None;
        for _ in 0..=MAX_FAILED {
            out = h.failed(org, addr, now);
        }
        out
    }

    #[test]
    fn a_lockout_is_per_organisation_and_lasts_the_window() {
        let h = GuestHub::default();
        let wait = lock_out(&h, "org_a", "10.0.0.1", T).expect("locked out");
        assert_eq!(wait, WINDOW_US / 1_000_000, "about the ten-minute window");
        assert!(h.locked("org_a", "10.0.0.1", T).is_some());
        // The same office address is not locked out of another organisation.
        assert!(h.locked("org_b", "10.0.0.1", T).is_none());
        assert!(h.failed("org_b", "10.0.0.1", T).is_none());
        // And the lockout ends with the window, not a day later.
        assert!(h.locked("org_a", "10.0.0.1", T + WINDOW_US + 1).is_none());
    }

    #[test]
    fn a_full_table_never_forgets_a_locked_address() {
        let h = GuestHub::default();
        for n in 0..MAX_ATTEMPTS {
            lock_out(&h, "org", &format!("a{n}"), T).expect("locked out");
        }
        // A new address arrives while every entry is locked.
        for _ in 0..3 {
            h.failed("org", "newcomer", T + 1);
        }
        for n in 0..MAX_ATTEMPTS {
            assert!(
                h.locked("org", &format!("a{n}"), T + 1).is_some(),
                "a{n} was evicted while locked"
            );
        }
    }

    #[test]
    fn one_organisation_cannot_hold_every_guest_socket() {
        let h = GuestHub::default();
        let mut held = vec![];
        for n in 0..MAX_ORG_SOCKETS {
            held.push(
                h.register("org_a", "ws", "call", &format!("g{n}"))
                    .expect("within the organisation's share"),
            );
        }
        assert!(
            h.register("org_a", "ws", "call", "one_more").is_none(),
            "over the organisation's share"
        );
        // Reopening a guest's own socket replaces it, within the share.
        assert!(h.register("org_a", "ws", "call", "g0").is_some());
        // Another organisation still gets sockets.
        assert!(h.register("org_b", "ws", "call", "g0").is_some());
        // A socket that goes frees its place.
        let last = held.pop().unwrap();
        h.unregister(
            "org_a",
            "call",
            &format!("g{}", MAX_ORG_SOCKETS - 1),
            last.token,
        );
        assert!(h.register("org_a", "ws", "call", "one_more").is_some());
    }

    #[test]
    fn asking_which_calls_live_holds_no_lock() {
        let h = std::sync::Arc::new(GuestHub::default());
        let mut sock = h.register("org", "ws", "call", "g").expect("a socket");
        let free = std::cell::Cell::new(false);
        h.retain_live("org", |_| {
            let (h, (tx, rx)) = (h.clone(), std::sync::mpsc::channel());
            std::thread::spawn(move || {
                h.send("org", "call", "g", serde_json::json!({}));
                let _ = tx.send(());
            });
            free.set(rx.recv_timeout(std::time::Duration::from_secs(2)).is_ok());
            false
        });
        assert!(free.get(), "the sockets were locked during the read");
        assert!(sock.frames.try_recv().is_ok());
        assert_eq!(*sock.close.borrow(), Some(4023));
    }
}
