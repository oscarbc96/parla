//! Each window keeps at most two Metal drawables (PAR-122): a drawable is a
//! window-sized BGRA surface (12 MB for a 1100 x 700 pt window on a 2x
//! display), and the third one of the default pool is idle memory.

#![cfg(target_os = "macos")]

use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};

fn metal_layer() -> Retained<AnyObject> {
    let class = AnyClass::get(c"CAMetalLayer").expect("QuartzCore is linked");
    // SAFETY: `+new` on a CALayer subclass returns a retained instance.
    unsafe { msg_send![class, new] }
}

fn max_drawables(layer: &AnyObject) -> usize {
    // SAFETY: `maximumDrawableCount` is an NSUInteger property of CAMetalLayer.
    unsafe { msg_send![layer, maximumDrawableCount] }
}

#[test]
fn a_window_layer_and_its_metal_sublayers_keep_two_drawables() {
    let root = metal_layer();
    let child = metal_layer();
    // SAFETY: `addSublayer:` takes a CALayer.
    unsafe {
        let _: () = msg_send![&*root, addSublayer: &*child];
    }
    assert_eq!(max_drawables(&root), 3, "CAMetalLayer's default pool");

    parla::platform::limit_layer_drawables(&root);

    assert_eq!(max_drawables(&root), parla::platform::MAX_DRAWABLES);
    assert_eq!(max_drawables(&child), parla::platform::MAX_DRAWABLES);
    assert_eq!(parla::platform::MAX_DRAWABLES, 2);
}
