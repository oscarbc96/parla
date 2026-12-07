use futures::executor::block_on;
use store::MemoryStore;

async fn memory() -> Box<MemoryStore> {
    Box::default()
}

store::contract_tests!(#[test], run = block_on, memory);
store::vector_contract_tests!(#[test], run = block_on, memory);
