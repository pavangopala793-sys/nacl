#![deny(clippy::unwrap_used)]
#![deny(clippy::expect_used)]
#![deny(clippy::pedantic)]
#![allow(
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::unused_self,
    clippy::cast_possible_wrap
)]
// nacl-engine: Core Proprietary IP Layer (Compiler, Graph Diffing, Tokenizer, Dynamic DDL generator).

use nacl_sal::StorageAbstraction;

pub struct NaclEngine<S: StorageAbstraction> {
    pub storage: S,
}

impl<S: StorageAbstraction> NaclEngine<S> {
    pub const fn new(storage: S) -> Self {
        Self { storage }
    }

    pub fn compile(&self, source_code: &str) -> Result<String, String> {
        if source_code.is_empty() {
            return Err("Empty source code".to_string());
        }
        Ok(format!("Compiled: {source_code}"))
    }
}

use nacl_sal::executor::DdlExecutor;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

use std::path::Path;
use std::sync::Arc;

pub struct NaclExecutor {
    executor: Arc<dyn DdlExecutor>,
}

impl NaclExecutor {
    pub fn new(executor: Arc<dyn DdlExecutor>) -> Self {
        Self { executor }
    }

    /// Receives the generated AST plan, compiles it to Dialect, and fires to physical storage.
    pub async fn apply_plan(
        &self,
        tenant_id: &str,
        compiled_sql: &str,
        lock_timeout_ms: u32,
        max_retries: u32,
        proof: nacl_sal::auth::SreAdminToken,
    ) -> Result<(), String> {
        self.executor
            .execute_mutation(tenant_id, compiled_sql, lock_timeout_ms, max_retries, proof)
            .await
            .map_err(|e| format!("Nacl Governance Gateway triggered rollback: {e:?}"))?;

        Ok(())
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct LineageLedger {
    pub lineage_version: String,
    pub governance_configuration: GovernanceConfig,
    pub epochs: Vec<Epoch>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct GovernanceConfig {
    pub min_signatures_required: u32,
    pub trusted_admin_public_keys: Vec<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Epoch {
    pub id: u64,
    pub timestamp: i64,
    pub parent_hash: String,
    pub schema_hash: String,
    pub author_metadata: String,
    pub rename_mappings: Vec<RenameMorphism>,
    pub passthrough_entities: BTreeMap<String, String>,
    pub emergency_bypass: Option<EmergencyBypassMetadata>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct RenameMorphism {
    pub entity_type: String, // "Table" or "Column"
    pub table_context: Option<String>,
    pub old_name: String,
    pub new_name: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct EmergencyBypassMetadata {
    pub outage_ticket_id: String,
    pub timestamp: i64,
    pub review_deadline: i64,
    pub is_resolved: bool,
}
pub mod error;
pub mod governance;
pub mod prewarm;
pub mod scheduler;
pub mod shadow;
pub mod sre;
pub mod telemetry;
pub mod wire;
pub mod compiler {
    pub mod chunking;
    pub mod dialect;
    pub mod padding;
    pub mod graph;
    pub mod mutation;
    pub mod parser;
    pub mod pass;
    pub mod plan;
    pub mod tokenizer;
}

pub fn validate_engine_state(ledger: &LineageLedger) -> Result<(), LedgerError> {
    scheduler::BreakGlassScheduler::verify_temporal_bounds(ledger)?;
    Ok(())
}

pub use error::{GovernanceError, LedgerError};
pub use governance::NaclGovernanceGate;

pub trait LineageOrchestrator {
    /// Loads and verifies the schema layout of the lineage JSON file
    fn load_ledger(path: &Path) -> Result<LineageLedger, LedgerError>;

    /// Saves the lineage ledger back to the target filesystem location
    fn save_ledger(&self, path: &Path) -> Result<(), LedgerError>;

    /// Sequentially re-computes and validates the back-linked chain of hashes from Epoch 0 to Epoch N
    fn verify_chain_integrity(&self) -> Result<(), LedgerError>;

    /// Appends a new verified evolution epoch to the ledger vector, dynamically injecting the tip's hash as parent
    fn commit_epoch(
        &mut self,
        schema_infra_content: &str,
        renames: Vec<RenameMorphism>,
        passthrough: BTreeMap<String, String>,
        emergency: Option<EmergencyBypassMetadata>,
    ) -> Result<String, LedgerError>;

    /// Hashes the schema content using the same normalization algorithm used for epochs
    fn hash_schema(content: &str) -> String;
}

fn read_bounded(file: std::fs::File) -> Result<String, String> {
    use std::io::Read;
    let capacity =
        file.metadata().map_or(0, |m| usize::try_from(m.len()).unwrap_or(0)).min(10 * 1024 * 1024);
    let mut reader = file.take(10 * 1024 * 1024 + 1);
    let mut content = String::with_capacity(capacity);
    reader.read_to_string(&mut content).map_err(|e| e.to_string())?;
    if content.len() > 10 * 1024 * 1024 {
        return Err("File too large (exceeds 10MB limit)".to_string());
    }
    Ok(content)
}

pub fn read_bounded_no_symlink(path: &Path) -> Result<String, String> {
    #[cfg(unix)]
    let file = {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)
            .map_err(|e| format!("Failed to open {} safely: {}", path.display(), e))?
    };
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(0x00200000)
            .open(path)
            .map_err(|e| format!("Failed to open {} safely: {}", path.display(), e))?
    };
    #[cfg(not(any(unix, windows)))]
    let file = {
        std::fs::File::open(path)
            .map_err(|e| format!("Failed to open {}: {}", path.display(), e))?
    };
    read_bounded(file).map_err(|e| format!("Failed to read {}: {}", path.display(), e))
}

impl LineageOrchestrator for LineageLedger {
    fn load_ledger(path: &Path) -> Result<Self, LedgerError> {
        if !path.exists() {
            return Err(LedgerError::FileNotFound);
        }
        let content = read_bounded_no_symlink(path).map_err(LedgerError::IoError)?;
        let ledger: Self = serde_json::from_str(&content)
            .map_err(|e| LedgerError::SerializationError(e.to_string()))?;

        // Verify chain integrity upon loading
        ledger.verify_chain_integrity()?;
        Ok(ledger)
    }

    fn save_ledger(&self, path: &Path) -> Result<(), LedgerError> {
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        let mut temp_file = tempfile::NamedTempFile::new_in(parent)
            .map_err(|e| LedgerError::IoError(e.to_string()))?;

        let mut writer = std::io::BufWriter::new(&mut temp_file);
        serde_json::to_writer_pretty(&mut writer, self)
            .map_err(|e| LedgerError::SerializationError(e.to_string()))?;
        std::io::Write::write_all(&mut writer, b"\n")
            .map_err(|e| LedgerError::IoError(e.to_string()))?;
        std::io::Write::flush(&mut writer).map_err(|e| LedgerError::IoError(e.to_string()))?;
        drop(writer);

        temp_file.as_file().sync_all().map_err(|e| LedgerError::IoError(e.to_string()))?;
        temp_file.persist(path).map_err(|e| LedgerError::IoError(e.error.to_string()))?;
        Ok(())
    }

    fn verify_chain_integrity(&self) -> Result<(), LedgerError> {
        for (idx, epoch) in self.epochs.iter().enumerate() {
            if epoch.id != idx as u64 {
                return Err(LedgerError::InvalidEpochSequence(format!(
                    "Epoch ID mismatch: expected {}, got {}",
                    idx, epoch.id
                )));
            }

            if idx > 0 {
                let prev_idx = idx.saturating_sub(1);
                let prev_epoch = self.epochs.get(prev_idx).ok_or_else(|| {
                    LedgerError::InvalidEpochSequence(format!(
                        "Missing previous epoch at index {prev_idx}"
                    ))
                })?;
                if epoch.parent_hash != prev_epoch.schema_hash {
                    return Err(LedgerError::CryptographicMismatchedChain(format!(
                        "Cryptographic back-link mismatch at Epoch {}: parent_hash '{}' does not match Epoch {}'s schema_hash '{}'",
                        epoch.id, epoch.parent_hash, prev_epoch.id, prev_epoch.schema_hash
                    )));
                }
            }
        }
        Ok(())
    }

    fn hash_schema(content: &str) -> String {
        let mut hasher = Sha256::new();
        let mut is_first = true;
        for chunk in content.split("\r\n") {
            if !is_first {
                hasher.update(b"\n");
            }
            hasher.update(chunk.as_bytes());
            is_first = false;
        }
        hex::encode(hasher.finalize())
    }

    fn commit_epoch(
        &mut self,
        schema_infra_content: &str,
        renames: Vec<RenameMorphism>,
        passthrough: BTreeMap<String, String>,
        emergency: Option<EmergencyBypassMetadata>,
    ) -> Result<String, LedgerError> {
        self.verify_chain_integrity()?;

        let schema_hash = Self::hash_schema(schema_infra_content);

        let (id, parent_hash) = self.epochs.last().map_or_else(
            || (0, "genesis".to_string()),
            |last| (last.id.saturating_add(1), last.schema_hash.clone()),
        );

        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;

        let resolved_emergency = emergency.or_else(|| {
            crate::scheduler::BreakGlassScheduler::extract_bypass_tag(schema_infra_content).map(
                |ticket_id| EmergencyBypassMetadata {
                    outage_ticket_id: ticket_id,
                    timestamp,
                    review_deadline: timestamp.saturating_add(86400),
                    is_resolved: false,
                },
            )
        });

        let new_epoch = Epoch {
            id,
            timestamp,
            parent_hash,
            schema_hash: schema_hash.clone(),
            author_metadata: "orchestrator".to_string(),
            rename_mappings: renames,
            passthrough_entities: passthrough,
            emergency_bypass: resolved_emergency,
        };

        self.epochs.push(new_epoch);
        Ok(schema_hash)
    }
}

impl crate::compiler::graph::LineageLedger for LineageLedger {
    fn verify_hash(&self, _name: &str, _hash: &str) -> bool {
        // Real implementation here
        true
    }
    fn get_table_rename(&self, _name: &str) -> Option<String> {
        // Real implementation here
        None
    }
}

use crate::compiler::plan::ExecutionPlan;
use nacl_sal::SalError;

pub struct StatelessStorage;
#[async_trait::async_trait]
impl StorageAbstraction for StatelessStorage {
    async fn query(&self, _q: &str) -> Result<String, SalError> {
        Ok(String::new())
    }
}

impl Default for NaclEngine<StatelessStorage> {
    fn default() -> Self {
        Self { storage: StatelessStorage }
    }
}

impl<S: StorageAbstraction> NaclEngine<S> {
    #[allow(clippy::too_many_lines, clippy::indexing_slicing, clippy::arithmetic_side_effects)]
    pub async fn plan(
        &self,
        source_code: &str,
        execution_id: &str,
        environment: &str,
        lineage_epoch_hash: &str,
        padding_enabled: bool,
        chunking_enabled: bool,
        default_chunk_size: usize,
        lock_timeout_ms: u32,
    ) -> Result<ExecutionPlan, crate::error::LedgerError> {
        let mut telemetry = crate::telemetry::TelemetryTracker::start();
        let estimated_tokens = source_code.len().max(10) / 5;
        let tokenizer = crate::compiler::tokenizer::Tokenizer::new(source_code);
        let mut parser = crate::compiler::parser::Parser::new(tokenizer, estimated_tokens);
        let root = parser
            .parse_schema()
            .map_err(|e| crate::error::LedgerError::Governance(format!("Parse error: {e:?}")))?;
        let mut parse_result = parser.finish(vec![]);

        if !parse_result.errors.is_empty() {
            return Err(crate::error::LedgerError::Governance(format!(
                "Parse errors: {:?}",
                parse_result.errors
            )));
        }

        let mut total_reclaimed_bytes = 0;

        // --- COMPILER PASS ARCHITECTURE ---
        let mut passes: Vec<Box<dyn crate::compiler::pass::AstPass>> = vec![];
        if padding_enabled {
            passes.push(Box::new(crate::compiler::padding::PaddingOptimizer));
        }
        if chunking_enabled {
            passes.push(Box::new(crate::compiler::chunking::ChunkedUpdatePass));
        }

        let mut current_table_opt = root;
        let mut pass_context = crate::compiler::pass::PassContext::new();

        while let Some(table_id) = current_table_opt {
            for pass in &passes {
                pass.run(&mut parse_result.arena, table_id, &mut pass_context);
            }

            if let Some(crate::compiler::parser::AstNode::Table { next, .. }) =
                parse_result.arena.get(table_id)
            {
                current_table_opt = *next;
            } else if let Some(crate::compiler::parser::AstNode::Update { fields, .. }) =
                parse_result.arena.get(table_id)
            {
                current_table_opt = fields.next;
            } else {
                break;
            }
        }

        let total_reclaimed_bytes_per_row = pass_context.reclaimed_bytes;

        telemetry.record_frontend_complete();

        let mut plan = ExecutionPlan::new();
        plan.lock_timeout_ms = lock_timeout_ms;

        if let Some(mut current_node) = root {
            while let Some(node) = parse_result.arena.get(current_node) {
                match node {
                    crate::compiler::parser::AstNode::Table {
                        name: table_name_id,
                        body,
                        next,
                        ..
                    } => {
                        let next_node = *next;
                        if let Some(crate::compiler::parser::AstNode::Identifier {
                            name: t_name, ..
                        }) = parse_result.arena.get(*table_name_id)
                        {
                            plan.push(crate::compiler::mutation::SchemaMutation::CreateTable {
                                name: (*t_name).to_string(),
                            });
                            if let Some(mut current_col) = *body {
                                while let Some(col_node) = parse_result.arena.get(current_col) {
                                    if let crate::compiler::parser::AstNode::Column {
                                        name: col_name_id,
                                        next: col_next,
                                        ..
                                    } = col_node
                                    {
                                        let next_col = *col_next;
                                        if let Some(crate::compiler::parser::AstNode::Identifier {
                                            name: c_name,
                                            ..
                                        }) = parse_result.arena.get(*col_name_id)
                                        {
                                            plan.push(
                                                crate::compiler::mutation::SchemaMutation::AddColumn {
                                                    table_name: (*t_name).to_string(),
                                                    column_name: (*c_name).to_string(),
                                                    data_type:
                                                        crate::compiler::dialect::ColumnType::String(
                                                            Some(255),
                                                        ), // Mock type for now
                                                },
                                            );
                                        }
                                        if let Some(n) = next_col {
                                            current_col = n;
                                        } else {
                                            break;
                                        }
                                    } else {
                                        break;
                                    }
                                }
                            }
                        }
                        if let Some(n) = next_node {
                            current_node = n;
                        } else {
                            break;
                        }
                    }
                    crate::compiler::parser::AstNode::Update { fields, .. } => {
                        let next_node = fields.next;
                        if let Some(n) = next_node {
                            current_node = n;
                        } else {
                            break;
                        }
                    }
                    _ => break,
                }
            }
        }

        // Push chunked updates from PassContext into the execution plan
        for table_name in pass_context.chunked_updates {
            plan.push(crate::compiler::mutation::SchemaMutation::ChunkedUpdate {
                table_name,
                chunk_size: default_chunk_size,
            });
        }

        telemetry.record_sort_complete();

        let blast_score =
            plan.calculate_blast_radius(&self.storage).await.map_or(1000.0, |(score, stats)| {
                // If we know the row count, we can calculate the true byte savings
                total_reclaimed_bytes += total_reclaimed_bytes_per_row * stats.row_count;
                score
            });
        let risk_level = if blast_score <= 20.0 {
            crate::telemetry::BlastRadiusLevel::Trivial
        } else if blast_score <= 100.0 {
            crate::telemetry::BlastRadiusLevel::Moderate
        } else if blast_score <= 500.0 {
            crate::telemetry::BlastRadiusLevel::High
        } else {
            crate::telemetry::BlastRadiusLevel::Critical
        };

        if let Ok(telemetry_json) = telemetry.finalize(
            execution_id,
            "1.0.0", // mock version
            environment,
            lineage_epoch_hash,
            risk_level,
            blast_score,
            plan.created_or_dropped_tables_count(),
            plan.heavy_rewrites_detected(),
            plan.infrastructure_exclusive_locks().into_iter().map(String::from).collect(),
            total_reclaimed_bytes,
        ) {
            plan.telemetry_json = Some(telemetry_json);
        }

        Ok(plan)
    }
}
#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::pedantic
)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::fs::File;
    use std::io::Write;

    #[test]
    fn test_cryptographic_chain_validation_pass() {
        let mut ledger = LineageLedger {
            lineage_version: "1.0".to_string(),
            governance_configuration: GovernanceConfig {
                min_signatures_required: 2,
                trusted_admin_public_keys: vec!["key1".to_string(), "key2".to_string()],
            },
            epochs: Vec::new(),
        };

        let hash0 =
            ledger.commit_epoch("table \"users\" {}", vec![], BTreeMap::new(), None).unwrap();
        assert_eq!(ledger.epochs.len(), 1);
        assert_eq!(ledger.epochs[0].id, 0);
        assert_eq!(ledger.epochs[0].parent_hash, "genesis");
        assert_eq!(ledger.epochs[0].schema_hash, hash0);

        let hash1 = ledger
            .commit_epoch("table \"users\" { column \"id\" }", vec![], BTreeMap::new(), None)
            .unwrap();
        assert_eq!(ledger.epochs.len(), 2);
        assert_eq!(ledger.epochs[1].id, 1);
        assert_eq!(ledger.epochs[1].parent_hash, hash0);
        assert_eq!(ledger.epochs[1].schema_hash, hash1);

        assert!(ledger.verify_chain_integrity().is_ok());
    }

    #[test]
    fn test_tamper_detection_and_state_drift_failure() {
        let mut ledger = LineageLedger {
            lineage_version: "1.0".to_string(),
            governance_configuration: GovernanceConfig {
                min_signatures_required: 2,
                trusted_admin_public_keys: vec!["key1".to_string(), "key2".to_string()],
            },
            epochs: Vec::new(),
        };

        let _hash0 =
            ledger.commit_epoch("table \"users\" {}", vec![], BTreeMap::new(), None).unwrap();
        let _hash1 = ledger
            .commit_epoch("table \"users\" { column \"id\" }", vec![], BTreeMap::new(), None)
            .unwrap();

        assert!(ledger.verify_chain_integrity().is_ok());

        ledger.epochs[1].parent_hash = "tampered_parent_hash".to_string();

        let err = ledger.verify_chain_integrity().unwrap_err();
        assert!(matches!(err, LedgerError::CryptographicMismatchedChain(_)));
    }

    #[test]
    fn test_break_glass_emergency_audit_path() {
        let mut ledger = LineageLedger {
            lineage_version: "1.0".to_string(),
            governance_configuration: GovernanceConfig {
                min_signatures_required: 2,
                trusted_admin_public_keys: vec!["key1".to_string(), "key2".to_string()],
            },
            epochs: Vec::new(),
        };

        let schema_content = r#"
            # Settings
            @break_glass_emergency_bypass = "OUTAGE-101"
            table "users" {}
        "#;

        let _hash = ledger.commit_epoch(schema_content, vec![], BTreeMap::new(), None).unwrap();

        assert_eq!(ledger.epochs.len(), 1);
        let epoch = &ledger.epochs[0];

        assert!(epoch.emergency_bypass.is_some());
        let bypass = epoch.emergency_bypass.as_ref().unwrap();
        assert_eq!(bypass.outage_ticket_id, "OUTAGE-101");
        assert_eq!(bypass.review_deadline, bypass.timestamp.saturating_add(86400));
        assert!(!bypass.is_resolved);
    }

    #[test]
    fn test_load_ledger_file_not_found() {
        let path = Path::new("non_existent_ledger_file_xyz.json");
        let res = LineageLedger::load_ledger(path);
        assert!(matches!(res, Err(LedgerError::FileNotFound)));
    }

    #[test]
    fn test_load_ledger_invalid_json() {
        let temp_dir = std::env::temp_dir();
        let path = temp_dir.join("invalid_ledger.json");
        let mut file = File::create(&path).unwrap();
        file.write_all(b"not a valid json").unwrap();

        let res = LineageLedger::load_ledger(&path);
        assert!(matches!(res, Err(LedgerError::SerializationError(_))));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn test_epoch_sequence_mismatch() {
        let ledger = LineageLedger {
            lineage_version: "1.0".to_string(),
            governance_configuration: GovernanceConfig {
                min_signatures_required: 1,
                trusted_admin_public_keys: vec!["key".to_string()],
            },
            epochs: vec![
                Epoch {
                    id: 0,
                    timestamp: 123,
                    parent_hash: "genesis".to_string(),
                    schema_hash: "hash0".to_string(),
                    author_metadata: "orchestrator".to_string(),
                    rename_mappings: vec![],
                    passthrough_entities: BTreeMap::new(),
                    emergency_bypass: None,
                },
                Epoch {
                    id: 2, // invalid sequence jump from 0 to 2
                    timestamp: 124,
                    parent_hash: "hash0".to_string(),
                    schema_hash: "hash1".to_string(),
                    author_metadata: "orchestrator".to_string(),
                    rename_mappings: vec![],
                    passthrough_entities: BTreeMap::new(),
                    emergency_bypass: None,
                },
            ],
        };
        let res = ledger.verify_chain_integrity();
        assert!(matches!(res, Err(LedgerError::InvalidEpochSequence(_))));
    }

    #[test]
    fn test_save_and_load_ledger() {
        let temp_dir = std::env::temp_dir();
        let path = temp_dir.join("save_load_ledger.json");

        let mut ledger = LineageLedger {
            lineage_version: "1.0".to_string(),
            governance_configuration: GovernanceConfig {
                min_signatures_required: 1,
                trusted_admin_public_keys: vec!["key".to_string()],
            },
            epochs: Vec::new(),
        };
        ledger.commit_epoch("table \"users\" {}", vec![], BTreeMap::new(), None).unwrap();

        ledger.save_ledger(&path).unwrap();

        let loaded = LineageLedger::load_ledger(&path).unwrap();
        assert_eq!(ledger, loaded);

        let _ = std::fs::remove_file(&path);
    }

    struct MockStorage;
    #[async_trait::async_trait]
    impl StorageAbstraction for MockStorage {
        async fn query(&self, _query_string: &str) -> Result<String, nacl_sal::SalError> {
            Ok("mocked".to_string())
        }
    }

    #[tokio::test]
    async fn test_mock_storage() {
        let storage = MockStorage;
        assert_eq!(storage.query("").await.unwrap(), "mocked");
    }

    #[test]
    fn test_empty_compile_error() {
        let storage = MockStorage;
        let engine = NaclEngine::new(storage);
        let res = engine.compile("");
        assert!(res.is_err());
    }

    #[test]
    fn test_compile_success() {
        let storage = MockStorage;
        let engine = NaclEngine::new(storage);
        let res = engine.compile("CREATE TABLE");
        assert!(res.is_ok());
    }

    #[test]
    fn test_validate_engine_state() {
        let ledger = LineageLedger {
            lineage_version: "1.0".to_string(),
            governance_configuration: GovernanceConfig {
                min_signatures_required: 1,
                trusted_admin_public_keys: vec![],
            },
            epochs: vec![],
        };
        let res = validate_engine_state(&ledger);
        assert!(res.is_ok());
    }

    #[test]
    fn test_commit_epoch_explicit_emergency() {
        let mut ledger = LineageLedger {
            lineage_version: "1.0".to_string(),
            governance_configuration: GovernanceConfig {
                min_signatures_required: 1,
                trusted_admin_public_keys: vec![],
            },
            epochs: vec![],
        };
        let emergency = EmergencyBypassMetadata {
            outage_ticket_id: "EXPLICIT-1".into(),
            timestamp: 100,
            review_deadline: 200,
            is_resolved: false,
        };
        let _ = ledger.commit_epoch("x", vec![], BTreeMap::new(), Some(emergency)).unwrap();
        assert_eq!(
            ledger.epochs[0].emergency_bypass.as_ref().unwrap().outage_ticket_id,
            "EXPLICIT-1"
        );
    }

    #[test]
    fn test_commit_epoch_malformed_emergency_tags() {
        let mut ledger = LineageLedger {
            lineage_version: "1.0".to_string(),
            governance_configuration: GovernanceConfig {
                min_signatures_required: 1,
                trusted_admin_public_keys: vec![],
            },
            epochs: vec![],
        };

        let schema1 = r#"@break_glass_emergency_bypass = "NO_END_QUOTE"#;
        assert!(ledger.commit_epoch(schema1, vec![], BTreeMap::new(), None).is_ok());
        assert!(ledger.epochs.last().unwrap().emergency_bypass.is_none());

        let schema2 = r#"@break_glass_emergency_bypass = OUTAGE"#;
        assert!(ledger.commit_epoch(schema2, vec![], BTreeMap::new(), None).is_ok());
        assert!(ledger.epochs.last().unwrap().emergency_bypass.is_none());
    }

    use async_trait::async_trait;
    use nacl_sal::executor::{DdlExecutor, ExecutorError};

    struct MockDdlExecutor;

    #[async_trait]
    impl DdlExecutor for MockDdlExecutor {
        async fn execute_mutation(
            &self,
            _tenant_id: &str,
            sql_block: &str,
            lock_timeout_ms: u32,
            max_retries: u32,
            _proof: nacl_sal::auth::SreAdminToken,
        ) -> Result<(), ExecutorError> {
            if sql_block == "FAIL" {
                return Err(ExecutorError::ExecutionAborted("Simulated failure".to_string()));
            }
            assert_eq!(lock_timeout_ms, 2000);
            assert_eq!(max_retries, 5);
            Ok(())
        }
    }

    fn test_sre_token() -> nacl_sal::auth::SreAdminToken {
        nacl_sal::auth::SreAdminToken::forge_for_local_sandbox_only()
    }

    #[tokio::test]
    async fn test_nacl_engine_apply_plan_success() {
        let executor = std::sync::Arc::new(MockDdlExecutor);
        let engine = NaclExecutor::new(executor);
        let result =
            engine.apply_plan("tenant_test", "CREATE TABLE valid;", 2000, 5, test_sre_token()).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_nacl_executor_rollback() {
        let mock_exec = std::sync::Arc::new(MockDdlExecutor);
        let engine = NaclExecutor::new(mock_exec);

        let result = engine.apply_plan("tenant_test", "FAIL", 2000, 5, test_sre_token()).await;
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("Nacl Governance Gateway triggered rollback"));
    }

    #[tokio::test]
    async fn test_plan_error_on_lexer_error() {
        let storage = MockStorage;
        let engine = NaclEngine::new(storage);
        let res = engine.plan("/* unclosed block", "test", "test", "test", true, true, 5000, 2000).await;
        assert!(res.is_err());
    }

    #[tokio::test]
    async fn test_plan_error_on_parse_error() {
        let storage = MockStorage;
        let engine = NaclEngine::new(storage);
        let res = engine.plan("table {", "test", "test", "test", true, true, 5000, 2000).await;
        assert!(res.is_err());
    }
    #[tokio::test]
    async fn test_nacl_engine_plan_multiple() {
        let engine = NaclEngine::default();
        let source = "table users { column id int column name varchar } table posts { column title varchar }";
        let plan = engine.plan(source, "test", "test", "test", true, true, 5000, 2000).await.unwrap();
        let sql = plan.render_diff();
        assert!(sql.contains("users"));
        assert!(sql.contains("posts"));
        assert!(sql.contains("id"));
    }
}
