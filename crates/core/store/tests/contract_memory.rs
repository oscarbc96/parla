use futures::executor::block_on;
use store::MemoryStore;

async fn memory() -> Box<MemoryStore> {
    Box::default()
}

store::contract_tests!(#[test], run = block_on, memory);
store::vector_contract_tests!(#[test], run = block_on, memory);

/// A case added to `contract.rs` but missing from the macro lists would never run.
#[test]
fn every_contract_case_is_listed() {
    macro_rules! names {
        ($id:ident ; $($n:ident),* $(,)?) => {
            const $id: &[&str] = &[$(stringify!($n)),*];
        };
    }
    store::contract_cases!(names, STORE);
    store::vector_contract_cases!(names, VECTORS);
    let mut listed: Vec<&str> = STORE.iter().chain(VECTORS).copied().collect();
    listed.sort_unstable();
    listed.dedup();

    let mut source: Vec<&str> = include_str!("../src/contract.rs")
        .lines()
        .filter_map(|l| l.strip_prefix("pub async fn "))
        .filter_map(|r| r.split(['(', '<']).next())
        .map(str::trim)
        .collect();
    source.sort_unstable();
    source.dedup();

    let missing: Vec<_> = source.iter().filter(|n| !listed.contains(n)).collect();
    let extra: Vec<_> = listed.iter().filter(|n| !source.contains(n)).collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "contract cases not listed in the macros: {missing:?}; listed but not in contract.rs: {extra:?}"
    );
}
