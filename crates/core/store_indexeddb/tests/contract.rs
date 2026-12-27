//! Every `store::contract` case against `IdbStore`, in the browser.

use wasm_bindgen_test::wasm_bindgen_test;

use crate::support::fresh;

store::contract_tests!(#[wasm_bindgen_test], fresh);

/// The vector-index cases need `VectorIndex`, which this store does not have
/// yet; they are skipped by name, never silently.
const VECTOR_CASES_SKIPPED: &[&str] = &[
    "vectors_round_trip_newest_first",
    "vectors_model_change_rebuilds",
    "vectors_pending_resumes_after_a_cursor",
    "vectors_cap_bounds_the_index",
    "vectors_cap_holds_after_deletes_reputs_and_clear",
    "vectors_follow_edits_and_deletes",
    "vectors_clear_removes_one_workspace",
    "vectors_stored_counts_every_model",
];

#[wasm_bindgen_test]
fn the_skipped_vector_cases_are_exactly_the_suite_s_vector_cases() {
    macro_rules! names {
        ($id:ident ; $($n:ident),* $(,)?) => {
            const $id: &[&str] = &[$(stringify!($n)),*];
        };
    }
    store::vector_contract_cases!(names, VECTORS);
    assert_eq!(VECTORS, VECTOR_CASES_SKIPPED);
}

/// A store case added to `contract.rs` is listed in the macro, so
/// `contract_tests!` runs it here; this checks the list against the source.
#[wasm_bindgen_test]
fn every_contract_case_is_listed() {
    macro_rules! names {
        ($id:ident ; $($n:ident),* $(,)?) => {
            const $id: &[&str] = &[$(stringify!($n)),*];
        };
    }
    store::contract_cases!(names, STORE);
    store::vector_contract_cases!(names, VECTORS);
    let source: Vec<&str> = include_str!("../../store/src/contract.rs")
        .lines()
        .filter_map(|l| l.strip_prefix("pub async fn "))
        .filter_map(|r| r.split(['(', '<']).next())
        .map(str::trim)
        .collect();
    for n in &source {
        assert!(
            STORE.contains(n) || VECTORS.contains(n),
            "{n} is not listed"
        );
    }
}
