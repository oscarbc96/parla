//! The platform sound slot keeps the playing sound alive and a second press
//! stops it before the restart.

use std::cell::RefCell;
use std::rc::Rc;

use parla::platform::playback::{Playback, Playing};

struct Fake(Rc<RefCell<Vec<&'static str>>>, &'static str);

impl Playing for Fake {
    fn stop(&self) {
        self.0.borrow_mut().push(self.1);
    }
}

#[test]
fn the_slot_holds_the_sound_until_the_next_one_replaces_it() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut slot = Playback::default();
    slot.replace(Some(Fake(log.clone(), "first")));
    assert!(slot.is_held(), "the sound is held while it plays");
    assert!(log.borrow().is_empty(), "nothing stopped it");
    slot.replace(Some(Fake(log.clone(), "second")));
    assert_eq!(*log.borrow(), ["first"], "a second press stops the first");
    slot.replace(None);
    assert_eq!(*log.borrow(), ["first", "second"]);
    assert!(!slot.is_held());
}
