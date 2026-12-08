use crate::common;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use common::*;
use parla_protocol::{Event, HistoryQuery, PostMessage};
use parla_server::store::Storage;

const THREADS: usize = 6;
const PER_THREAD: usize = 40;

#[test]
fn concurrent_writers_keep_seq_gapless_and_ts_increasing() {
    let f = fx();
    let convs: Vec<String> = (0..3)
        .map(|i| f.channel(&format!("c{i}"), &[&f.bob, &f.carol]).id)
        .collect();
    let before = f.s.log_head(&f.ws).unwrap();
    let users = [f.alice.clone(), f.bob.clone(), f.carol.clone()];
    let mut hs = vec![];
    for t in 0..THREADS {
        let (s, clock, ws) = (f.s.clone(), f.clock.clone(), f.ws.clone());
        let (convs, users) = (convs.clone(), users.clone());
        hs.push(std::thread::spawn(move || {
            for i in 0..PER_THREAD {
                // Clock stands still, steps back and jumps forward.
                match (t + i) % 4 {
                    0 => clock.set(1_000_000_000),
                    1 => clock.set(500),
                    2 => clock.set(2_000_000_000 + (i as u64)),
                    _ => {}
                }
                let c = &convs[(t + i) % convs.len()];
                s.post_message(
                    &ws,
                    &users[t % 3],
                    c,
                    PostMessage::text(format!("t{t} i{i}")),
                )
                .unwrap();
            }
        }));
    }
    for h in hs {
        h.join().unwrap();
    }
    let total = (THREADS * PER_THREAD) as u64;
    let head = f.s.log_head(&f.ws).unwrap();
    // Each post adds one message_posted and possibly one read_marker for the author.
    assert!(head >= before + total);
    let page = f.s.events_raw(&f.ws, 0, 1_000_000).unwrap();
    let seqs: Vec<u64> = page.iter().map(|e| e.seq).collect();
    assert_eq!(
        seqs,
        (1..=head).collect::<Vec<_>>(),
        "gapless and strictly increasing"
    );
    // Per conversation, ts strictly increases in log order.
    let mut last: BTreeMap<String, u64> = BTreeMap::new();
    let mut n = 0;
    for e in &page {
        if e.kind == "message_posted" {
            let c = e.payload["conversation"].as_str().unwrap().to_string();
            let ts = e.payload["ts"].as_u64().unwrap();
            let prev = last.insert(c, ts).unwrap_or(0);
            assert!(ts > prev, "ts must increase per conversation");
            n += 1;
        }
    }
    assert_eq!(n, total);
    // And history agrees: all ts unique.
    for c in &convs {
        let h =
            f.s.history(
                &f.ws,
                &f.alice,
                c,
                &HistoryQuery {
                    limit: Some(200),
                    ..Default::default()
                },
            )
            .unwrap();
        let set: BTreeSet<u64> = h.messages.iter().map(|m| m.ts).collect();
        assert_eq!(set.len(), h.messages.len());
    }
}

#[test]
fn ts_is_strictly_increasing_when_clock_is_frozen_or_goes_back() {
    let f = fx();
    let c = f.channel("general", &[]);
    f.clock.set(10_000);
    let a = f.post(&f.alice, &c.id, "a").ts;
    let b = f.post(&f.alice, &c.id, "b").ts;
    f.clock.set(5);
    let d = f.post(&f.alice, &c.id, "c").ts;
    assert!(a < b && b < d);
    assert_eq!(a, 10_000);
    assert_eq!(b, 10_001);
    f.clock.set(1_000_000);
    assert_eq!(f.post(&f.alice, &c.id, "e").ts, 1_000_000);
}

#[test]
fn bootstrap_then_replay_misses_and_duplicates_nothing() {
    let f = fx();
    let convs: Vec<String> = (0..2)
        .map(|i| f.channel(&format!("c{i}"), &[&f.bob]).id)
        .collect();
    let stop = Arc::new(AtomicBool::new(false));
    let mut writers = vec![];
    for t in 0..3 {
        let (s, ws, convs, stop) = (f.s.clone(), f.ws.clone(), convs.clone(), stop.clone());
        let user = if t == 0 {
            f.alice.clone()
        } else {
            f.bob.clone()
        };
        writers.push(std::thread::spawn(move || {
            let mut i = 0;
            while !stop.load(Ordering::Relaxed) {
                s.post_message(
                    &ws,
                    &user,
                    &convs[i % 2],
                    PostMessage::text(format!("w{t}-{i}")),
                )
                .unwrap();
                i += 1;
            }
        }));
    }
    let mut snaps = vec![];
    for _ in 0..25 {
        let b = f.s.bootstrap(&f.ws, &f.bob).unwrap();
        let latest: BTreeMap<String, u64> = b
            .conversations
            .iter()
            .map(|c| (c.id.clone(), c.latest.unwrap_or(0)))
            .collect();
        snaps.push((b.seq, latest));
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    stop.store(true, Ordering::Relaxed);
    for w in writers {
        w.join().unwrap();
    }
    for (seq, latest) in snaps {
        let page = f.s.events_after(&f.ws, &f.bob, seq, 1_000_000).unwrap();
        assert!(!page.has_more);
        let mut seen: BTreeMap<String, Vec<u64>> = BTreeMap::new();
        for e in &page.events {
            assert!(e.seq > seq);
            if e.kind == "message_posted" {
                seen.entry(e.conversation.clone().unwrap())
                    .or_default()
                    .push(e.payload["ts"].as_u64().unwrap());
            }
        }
        for c in &convs {
            let all = f.s.history(
                &f.ws,
                &f.bob,
                c,
                &HistoryQuery {
                    limit: Some(200),
                    ..Default::default()
                },
            );
            let _ = all;
            // Every message newer than the snapshot's latest appears exactly once after seq.
            let mut want: Vec<u64> = vec![];
            let mut before = None;
            loop {
                let h =
                    f.s.history(
                        &f.ws,
                        &f.bob,
                        c,
                        &HistoryQuery {
                            before,
                            limit: Some(200),
                            ..Default::default()
                        },
                    )
                    .unwrap();
                want.extend(h.messages.iter().map(|m| m.ts).filter(|ts| *ts > latest[c]));
                if !h.has_more {
                    break;
                }
                before = h.messages.last().map(|m| m.ts);
            }
            want.sort();
            let mut got = seen.remove(c).unwrap_or_default();
            got.sort();
            assert_eq!(got, want, "snapshot at seq {seq}");
        }
    }
}

#[test]
fn replay_frames_roundtrip_for_posts() {
    let f = fx();
    let c = f.channel("general", &[&f.bob]);
    let m = f.post(&f.alice, &c.id, "hello");
    let page = f.s.events_after(&f.ws, &f.bob, 0, 100).unwrap();
    let frames = f.s.frames(&f.ws, &f.bob, &page.events).unwrap();
    assert!(
        frames
            .iter()
            .any(|d| matches!(&d.event, Event::MessagePosted { message } if message.ts == m.ts))
    );
    // Frames are strictly in seq order.
    assert!(frames.windows(2).all(|w| w[0].seq < w[1].seq));
}
