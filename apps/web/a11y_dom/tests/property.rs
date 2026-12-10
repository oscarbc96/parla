//! Incremental application equals a fresh build, for any sequence of trees.

use a11y_dom::{Mirror, apply};
use proptest::prelude::*;

use crate::aria::{Spec, build, spec};
use crate::support::FakeDom;

fn fresh(specs: &[Spec], scale: f64) -> FakeDom {
    let mut page = FakeDom::default();
    apply(&Mirror::new().update(build(specs), scale), &mut page);
    page
}

proptest! {
    #[test]
    fn incremental_equals_fresh(
        frames in proptest::collection::vec(proptest::collection::vec(spec(), 0..30), 1..5),
        scale in prop_oneof![Just(1.0), Just(2.0)],
    ) {
        let mut mirror = Mirror::new();
        let mut page = FakeDom::default();
        for specs in &frames {
            apply(&mirror.update(build(specs), scale), &mut page);
        }
        let last = frames.last().unwrap();
        let expected = fresh(last, scale);
        prop_assert_eq!(page.render(), expected.render());
        // Nothing the tree dropped is still remembered.
        prop_assert_eq!(page.known(), expected.known());
    }

    #[test]
    fn replaying_a_frame_changes_nothing(specs in proptest::collection::vec(spec(), 0..30)) {
        let mut mirror = Mirror::new();
        mirror.update(build(&specs), 1.0);
        prop_assert!(mirror.update(build(&specs), 1.0).is_empty());
    }
}
