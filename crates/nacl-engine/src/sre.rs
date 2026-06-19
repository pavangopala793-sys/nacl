// NACL-54: Automated Rollbacks & LLM Feedback Loop (The Autonomous SRE)
use crate::compiler::parser::{AstArena, AstNode, NodeId};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use std::fmt;

#[derive(Debug)]
pub enum SreError {
    ValidationError(String),
    ConstraintError(String),
    HealingRetriesExceeded,
    DbError(String),
    Disabled,
}

impl fmt::Display for SreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ValidationError(msg) => write!(f, "Compile validation failed: {msg}"),
            Self::ConstraintError(msg) => write!(f, "Database constraint failed: {msg}"),
            Self::HealingRetriesExceeded => write!(f, "LLM self-healing max retries exceeded"),
            Self::DbError(msg) => write!(f, "Database query execution failed: {msg}"),
            Self::Disabled => write!(f, "Feature not enabled"),
        }
    }
}

impl std::error::Error for SreError {}

/// Dynamic SQL identifier validation to prevent injection.
/// Checks that the given dynamic identifier exists as a validated table or column in the current AST.
pub fn validate_identifier(
    ident: &str,
    arena: &AstArena<'_>,
    roots: &[NodeId],
) -> Result<(), SreError> {
    let mut exists = false;
    for &root in roots {
        let mut curr = Some(root);
        while let Some(node_id) = curr {
            if let Some(node) = arena.get(node_id) {
                match node {
                    AstNode::Table { name, body, next, .. } => {
                        // Check table name
                        if let Some(AstNode::Identifier { name: t_name, .. }) = arena.get(*name) {
                            if *t_name == ident {
                                exists = true;
                                break;
                            }
                        }
                        // Check columns inside table body
                        let mut col_curr = *body;
                        while let Some(col_id) = col_curr {
                            if let Some(AstNode::Column {
                                name: col_name, next: col_next, ..
                            }) = arena.get(col_id)
                            {
                                if let Some(AstNode::Identifier { name: c_name, .. }) =
                                    arena.get(*col_name)
                                {
                                    if *c_name == ident {
                                        exists = true;
                                        break;
                                    }
                                }
                                col_curr = *col_next;
                            } else {
                                break;
                            }
                        }
                        if exists {
                            break;
                        }
                        curr = *next;
                    }
                    _ => {
                        curr = None;
                    }
                }
            } else {
                break;
            }
        }
        if exists {
            break;
        }
    }

    if exists {
        Ok(())
    } else {
        Err(SreError::ValidationError(format!(
            "Dynamic SQL identifier '{ident}' not found in validated schema AST whitelist"
        )))
    }
}

/// LLM Schema Healing interface
pub trait SchemaHealingLlmProvider: Send + Sync {
    fn heal_schema(&self, schema_infra: &str, compiler_error: &str) -> Result<String, String>;
}

pub struct MockHealingLlmProvider {
    pub should_fail: bool,
}

impl SchemaHealingLlmProvider for MockHealingLlmProvider {
    fn heal_schema(&self, schema_infra: &str, compiler_error: &str) -> Result<String, String> {
        if self.should_fail {
            return Err("LLM failed to converge on a valid schema".to_string());
        }
        // Mock a simple correction: if it contains an error-trigger word, replace/clean it
        if compiler_error.contains("Syntax error") || schema_infra.contains("ERR_TRIGGER") {
            Ok(schema_infra.replace("ERR_TRIGGER", "users"))
        } else {
            Ok(schema_infra.to_string())
        }
    }
}

/// Self-healing loop orchestration.
/// Iteratively feeds AST errors back to the LLM up to a limit of 3 retries.
pub fn run_self_healing_compile(
    mut schema_infra: String,
    llm: &dyn SchemaHealingLlmProvider,
    compiler_fn: &dyn Fn(&str) -> Result<String, String>,
) -> Result<String, SreError> {
    const MAX_RETRIES: usize = 3;
    let mut retries = 0;

    loop {
        match compiler_fn(&schema_infra) {
            Ok(compiled) => return Ok(compiled),
            Err(e) => {
                if retries >= MAX_RETRIES {
                    return Err(SreError::HealingRetriesExceeded);
                }
                let attempt = retries.saturating_add(1);
                println!(
                    "AST Compilation failed. Querying LLM self-healing (Attempt {attempt}/{MAX_RETRIES})..."
                );
                schema_infra = llm.heal_schema(&schema_infra, &e).map_err(|err| {
                    SreError::ValidationError(format!("LLM healing error: {err}"))
                })?;
                retries = retries.saturating_add(1);
            }
        }
    }
}

/// Telemetry structure emitted during soft-quarantine
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct QuarantineAlert {
    pub event_type: String,
    pub timestamp: i64,
    pub table_name: String,
    pub constraint_name: String,
    pub quarantine_partition: String,
    pub violation_count: u64,
    pub reconciliation_id: String,
}

/// Bounded Non-blocking webhook dispatcher for SRE notifications
#[derive(Clone)]
pub struct SreWebhookDispatcher {
    sender: mpsc::Sender<QuarantineAlert>,
}

impl SreWebhookDispatcher {
    #[must_use]
    pub fn new(capacity: usize) -> (Self, mpsc::Receiver<QuarantineAlert>) {
        let (sender, receiver) = mpsc::channel(capacity);
        (Self { sender }, receiver)
    }

    /// Asynchronous non-blocking dispatch of quarantine alerts.
    /// Spawns a background task and uses `try_send` to avoid blocking database transactions.
    pub fn dispatch_alert(&self, alert: QuarantineAlert) {
        let sender = self.sender.clone();
        tokio::spawn(async move {
            if let Err(e) = sender.try_send(alert) {
                eprintln!("Failed to dispatch SRE alert asynchronously: {e:?}");
            }
        });
    }
}

/// Compensating Saga Soft Quarantine Protocol.
/// Partition the target table under the hood into active and quarantine tables.
pub struct SoftQuarantineOrchestrator<S: nacl_sal::StorageAbstraction> {
    storage: S,
    dispatcher: SreWebhookDispatcher,
}

impl<S: nacl_sal::StorageAbstraction> SoftQuarantineOrchestrator<S> {
    pub const fn new(storage: S, dispatcher: SreWebhookDispatcher) -> Self {
        Self { storage, dispatcher }
    }

    /// Validates table data and logical quarantine if violates constraint
    pub async fn execute_quarantine(
        &self,
        table_name: &str,
        constraint_column: &str,
        invalid_value: &str,
        reconciliation_id: &str,
    ) -> Result<u64, SreError> {
        // Step 1: Mock checking for violating records count
        let count_query = format!(
            "SELECT COUNT(*) FROM {table_name} WHERE {constraint_column} = '{invalid_value}'"
        );
        let count_str =
            self.storage.query(&count_query).await.map_err(|e| SreError::DbError(e.to_string()))?;

        let violation_count: u64 = count_str.trim().parse().unwrap_or(0);

        if violation_count > 0 {
            // Step 2: Quarantine records by updating partition field or moving to quarantine partition
            let quarantine_query = format!(
                "UPDATE {table_name} SET is_quarantined = TRUE WHERE {constraint_column} = '{invalid_value}'"
            );
            self.storage
                .query(&quarantine_query)
                .await
                .map_err(|e| SreError::DbError(e.to_string()))?;

            // Step 3: Dispatch async alert out-of-band
            let alert = QuarantineAlert {
                event_type: "gravitas.violations.detected".to_string(),
                timestamp: chrono::Utc::now().timestamp(),
                table_name: table_name.to_string(),
                constraint_name: format!("valid_{constraint_column}_check"),
                quarantine_partition: format!("{table_name}_quarantine"),
                violation_count,
                reconciliation_id: reconciliation_id.to_string(),
            };
            self.dispatcher.dispatch_alert(alert);
        }

        Ok(violation_count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler::parser::{AstArena, AstNode, Span};
    use async_trait::async_trait;
    use nacl_sal::SalError;

    struct MockStorage;

    #[async_trait]
    impl nacl_sal::StorageAbstraction for MockStorage {
        async fn query(&self, query_string: &str) -> Result<String, SalError> {
            if query_string.contains("COUNT") {
                Ok("42".to_string())
            } else {
                Ok("success".to_string())
            }
        }
    }

    #[test]
    fn test_validate_identifier_whitelisted() -> Result<(), crate::compiler::parser::ParseError> {
        let mut arena = AstArena::new(10);
        let t_ident =
            arena.push(AstNode::Identifier { name: "users", span: Span { start: 0, end: 5 } })?;
        let c_ident =
            arena.push(AstNode::Identifier { name: "email", span: Span { start: 6, end: 11 } })?;

        let col = arena.push(AstNode::Column {
            name: c_ident,
            data_type: c_ident,
            next: None,
            span: Span { start: 6, end: 11 },
        })?;

        let table = arena.push(AstNode::Table {
            name: t_ident,
            body: Some(col),
            next: None,
            span: Span { start: 0, end: 11 },
        })?;

        assert!(validate_identifier("users", &arena, &[table]).is_ok());
        assert!(validate_identifier("email", &arena, &[table]).is_ok());
        assert!(validate_identifier("nonexistent", &arena, &[table]).is_err());
        Ok(())
    }

    #[test]
    fn test_self_healing_success() -> Result<(), SreError> {
        let llm = MockHealingLlmProvider { should_fail: false };
        let comp = |schema: &str| {
            if schema.contains("ERR_TRIGGER") {
                Err("Syntax error: invalid keyword ERR_TRIGGER".to_string())
            } else {
                Ok(format!("Compiled: {schema}"))
            }
        };

        let res = run_self_healing_compile("CREATE TABLE ERR_TRIGGER;".to_string(), &llm, &comp)?;
        assert_eq!(res, "Compiled: CREATE TABLE users;");
        Ok(())
    }

    #[test]
    fn test_self_healing_exceeds_retries() -> Result<(), SreError> {
        let llm = MockHealingLlmProvider { should_fail: false };
        let comp = |_schema: &str| Err("Syntax error".to_string());

        let res = run_self_healing_compile("CREATE TABLE ERR_TRIGGER;".to_string(), &llm, &comp);
        match res {
            Err(SreError::HealingRetriesExceeded) => Ok(()),
            _ => Err(SreError::ValidationError("Expected HealingRetriesExceeded".to_string())),
        }
    }

    #[tokio::test]
    async fn test_soft_quarantine_flow() -> Result<(), SreError> {
        let (dispatcher, mut rx) = SreWebhookDispatcher::new(10);
        let orchestrator = SoftQuarantineOrchestrator::new(MockStorage, dispatcher);

        let res =
            orchestrator.execute_quarantine("users", "email", "bad@email.com", "rec-123").await?;
        assert_eq!(res, 42);

        // Verify alert was received out-of-band
        if let Some(a) = rx.recv().await {
            assert_eq!(a.table_name, "users");
            assert_eq!(a.violation_count, 42);
            assert_eq!(a.event_type, "gravitas.violations.detected");
            Ok(())
        } else {
            Err(SreError::ValidationError("No alert received".to_string()))
        }
    }
}
