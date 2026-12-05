//! A localized string with arguments is formatted on every render, so its
//! arguments are borrowed: no copy of an argument name or of a string value.
//! A separate binary: its `#[global_allocator]` counts the whole process, so
//! everything is measured from one test.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, Ordering};

use i18n::{LocalizedText, Localizer};

i18n::namespace!("alloc", folder = "tests/fixtures/alloc/i18n");

struct Counting;

static ALLOCS: AtomicU64 = AtomicU64::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

/// Allocations of one call of `f`: the lowest of a few rounds, so a stray
/// allocation of the test harness does not count.
fn per_call(mut f: impl FnMut()) -> u64 {
    const CALLS: u64 = 100;
    for _ in 0..CALLS {
        f();
    }
    (0..5)
        .map(|_| {
            let before = ALLOCS.load(Ordering::Relaxed);
            for _ in 0..CALLS {
                f();
            }
            (ALLOCS.load(Ordering::Relaxed) - before) / CALLS
        })
        .min()
        .unwrap()
}

#[test]
fn arguments_are_borrowed_when_formatting() {
    let loc = Localizer::new(vec!["en".parse().unwrap()], &[&CATALOG]).unwrap();
    let name = String::from("Ada Lovelace");
    assert_eq!(
        t!(loc, "mention", name = name.as_str(), count = 3),
        "Ada Lovelace sent 3 messages"
    );
    let stored = LocalizedText::new("alloc", "mention")
        .with("name", name.as_str())
        .with("count", 3);
    assert_eq!(loc.text(&stored), "Ada Lovelace sent 3 messages");

    // What formatting costs with the arguments already borrowed: the
    // argument list, the number and the output string.
    let floor = per_call(|| {
        let mut args = i18n::FluentArgs::with_capacity(2);
        args.set("name", name.as_str());
        args.set("count", 3);
        std::hint::black_box(loc.format("alloc", "mention", Some(&args)));
    });
    let text = per_call(|| {
        std::hint::black_box(loc.text(&stored));
    });
    let macro_str = per_call(|| {
        std::hint::black_box(t!(loc, "mention", name = name.as_str(), count = 3));
    });
    println!("allocations per call: floor {floor}, text {text}, t! {macro_str}");
    assert_eq!(text, floor, "Localizer::text copies its arguments");
    assert_eq!(macro_str, floor, "t! copies its arguments");
}
