#![no_main]

use libfuzzer_sys::fuzz_target;
use gravitas_engine::{GravitasEngine, LineageLedger, LineageOrchestrator};
use gravitas_sal::StorageAbstraction;

struct MockStorage;

impl StorageAbstraction for MockStorage {
    fn query(&self, _query_string: &str) -> Result<String, String> {
        Ok("mocked".to_string())
    }
}

fuzz_target!(|data: &[u8]| {
    // 1. Stress test the core string compilation logic
    if let Ok(s) = std::str::from_utf8(data) {
        let engine = GravitasEngine::new(MockStorage);
        let _ = engine.compile(s);
    }

    // 2. Stress test the LineageLedger deserialization and chain integrity verification
    if let Ok(ledger) = serde_json::from_slice::<LineageLedger>(data) {
        let _ = ledger.verify_chain_integrity();
    }
});
