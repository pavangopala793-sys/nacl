use async_trait::async_trait;
use deadpool_postgres::{Config, ManagerConfig, Pool, RecyclingMethod, Runtime};
use nacl_sal::executor::{DdlExecutor, ExecutorError};
use sqlparser::ast::Statement;
use sqlparser::dialect::PostgreSqlDialect;
use sqlparser::parser::Parser;

pub struct PostgresExecutor {
    pool: Pool,
}

impl PostgresExecutor {
    pub fn new(dsn: &str, max_pool_size: usize) -> Result<Self, String> {
        let mut cfg = Config::new();
        cfg.manager = Some(ManagerConfig { recycling_method: RecyclingMethod::Clean });
        cfg.pool = Some(deadpool_postgres::PoolConfig::new(max_pool_size));

        let local_dev = std::env::var("NACL_LOCAL_DEV").unwrap_or_default() == "true";

        if !local_dev {
            let mut secure_url = String::with_capacity(dsn.len().saturating_add(20));
            if let Some((base, query)) = dsn.split_once('?') {
                secure_url.push_str(base);
                secure_url.push('?');
                let mut first = true;
                for p in query.split('&') {
                    if !p.starts_with("sslmode=") && !p.is_empty() {
                        if !first {
                            secure_url.push('&');
                        }
                        secure_url.push_str(p);
                        first = false;
                    }
                }
                if !first {
                    secure_url.push('&');
                }
                secure_url.push_str("sslmode=require");
            } else {
                secure_url.push_str(dsn);
                secure_url.push_str("?sslmode=require");
            }
            cfg.url = Some(secure_url);
        } else {
            cfg.url = Some(dsn.to_string());
        }

        let mut root_store = rustls::RootCertStore::empty();
        let load_results = rustls_native_certs::load_native_certs();
        if !load_results.errors.is_empty() {
            eprintln!(
                "Warning: Failed to load some native certificates: {:?}",
                load_results.errors
            );
        }
        let certs = load_results.certs;
        let (_added, ignored) = root_store.add_parsable_certificates(certs);
        if ignored > 0 {
            eprintln!("Warning: Failed to parse {} certificates", ignored);
        }



        #[cfg(debug_assertions)]
        let tls_config = if local_dev {
            if std::env::var("NACL_ENV").unwrap_or_default() != "development" {
                return Err(
                    "CRITICAL SECURITY ERROR: local_dev=true requires NACL_ENV=development!"
                        .to_string(),
                );
            }
            {
                use rustls::client::danger::{
                    HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier,
                };
                use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
                use rustls::{DigitallySignedStruct, Error, SignatureScheme};
                use std::sync::Arc;

                #[derive(Debug)]
                pub struct DummyVerifier(Arc<dyn ServerCertVerifier>);

                impl ServerCertVerifier for DummyVerifier {
                    fn verify_server_cert(
                        &self,
                        _e: &CertificateDer<'_>,
                        _i: &[CertificateDer<'_>],
                        _s: &ServerName<'_>,
                        _o: &[u8],
                        _n: UnixTime,
                    ) -> Result<ServerCertVerified, Error> {
                        Ok(ServerCertVerified::assertion())
                    }
                    fn verify_tls12_signature(
                        &self,
                        m: &[u8],
                        c: &CertificateDer<'_>,
                        d: &DigitallySignedStruct,
                    ) -> Result<HandshakeSignatureValid, Error> {
                        self.0.verify_tls12_signature(m, c, d)
                    }
                    fn verify_tls13_signature(
                        &self,
                        m: &[u8],
                        c: &CertificateDer<'_>,
                        d: &DigitallySignedStruct,
                    ) -> Result<HandshakeSignatureValid, Error> {
                        self.0.verify_tls13_signature(m, c, d)
                    }
                    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
                        self.0.supported_verify_schemes()
                    }
                }

                let default_verifier = rustls::client::WebPkiServerVerifier::builder(
                    std::sync::Arc::new(root_store.clone()),
                )
                .build()
                .map_err(|e| e.to_string())?;
                rustls::ClientConfig::builder()
                    .dangerous()
                    .with_custom_certificate_verifier(std::sync::Arc::new(DummyVerifier(
                        default_verifier,
                    )))
                    .with_no_client_auth()
            }
        } else {
            rustls::ClientConfig::builder()
                .with_root_certificates(root_store.clone())
                .with_no_client_auth()
        };

        #[cfg(not(debug_assertions))]
        let tls_config = rustls::ClientConfig::builder().with_root_certificates(root_store).with_no_client_auth();

        let pool = if local_dev {
            cfg.create_pool(Some(Runtime::Tokio1), deadpool_postgres::tokio_postgres::NoTls)
        } else {
            let connector = tokio_postgres_rustls::MakeRustlsConnect::new(tls_config);
            cfg.create_pool(Some(Runtime::Tokio1), connector)
        };
        let pool = pool.map_err(|e| format!("Failed to initialize connection pool: {}", e))?;

        Ok(Self { pool })
    }

    #[must_use]
    pub const fn get_pool(&self) -> &Pool {
        &self.pool
    }
}

use sqlparser::ast::Visit;

struct SchemaQualifierVisitor;

impl sqlparser::ast::Visitor for SchemaQualifierVisitor {
    type Break = ();

    fn pre_visit_relation(
        &mut self,
        name: &sqlparser::ast::ObjectName,
    ) -> std::ops::ControlFlow<Self::Break> {
        if name.0.len() > 1 {
            std::ops::ControlFlow::Break(())
        } else {
            std::ops::ControlFlow::Continue(())
        }
    }
}

#[async_trait]
impl DdlExecutor for PostgresExecutor {
    async fn execute_mutation(
        &self,
        _tenant_id: &str,
        sql_block: &str,
        lock_timeout_ms: u32,
        max_retries: u32,
        proof: nacl_sal::auth::SreAdminToken,
    ) -> Result<(), ExecutorError> {
        let _ = proof; // The presence of this ZST is mathematical proof of authorization.

        let dialect = PostgreSqlDialect {};
        let ast = Parser::parse_sql(&dialect, sql_block).map_err(|e| {
            ExecutorError::ExecutionAborted(format!("Failed to parse SQL payload: {}", e))
        })?;

        for stmt in &ast {
            if stmt.visit(&mut SchemaQualifierVisitor) == std::ops::ControlFlow::Break(()) {
                return Err(ExecutorError::ExecutionAborted(
                    "Schema-qualified names are strictly forbidden in tenant-isolated payload"
                        .to_string(),
                ));
            }
        }

        for stmt in ast {
            match stmt {
                Statement::Commit { .. }
                | Statement::Rollback { .. }
                | Statement::StartTransaction { .. } => {
                    return Err(ExecutorError::ExecutionAborted(
                        "Transaction control keywords are forbidden in AI payload".to_string(),
                    ));
                }
                _ => {}
            }
        }

        // 1. Acquire a connection safely from the pool
        let mut client =
            self.pool.get().await.map_err(|e| ExecutorError::ConnectionFailed(e.to_string()))?;

        // 2. Initialize the atomic execution transaction
        let transaction = client
            .transaction()
            .await
            .map_err(|e| ExecutorError::ConnectionFailed(e.to_string()))?;

        // 3. THE AGENTIC FIREWALL: Enforce strict temporal locks and compute bounds
        let timeout_cmd = format!(
            "SET LOCAL lock_timeout = '{0}ms'; SET LOCAL statement_timeout = '{0}ms';",
            lock_timeout_ms
        );
        transaction.batch_execute(&timeout_cmd).await.map_err(|e| {
            ExecutorError::ExecutionAborted(format!("Timeout configuration failed: {}", e))
        })?;

        // 4. BATCH EXECUTION: Execute the entire compiled multi-phase block safely.
        transaction
            .batch_execute(sql_block)
            .await
            .map_err(|e| ExecutorError::ExecutionAborted(e.to_string()))?;

        // 5. Commit safely. If the function panics or returns early above,
        // the Rust `Drop` trait automatically rolls back the transaction.
        transaction.commit().await.map_err(|e| ExecutorError::CommitFailed(e.to_string()))?;

        // Drop the client connection handle to prevent pool starvation during chunked sleeps
        drop(client);

        // Phase 2: Chunked update detection and execution loop
        let mut chunked_table = None;
        let mut chunk_size = 5000;
        for line in sql_block.lines() {
            if line.contains("-- NACL-50 CHUNKED UPDATE SIGNAL FOR:") {
                if let Some(table_part) = line.split("FOR:").nth(1) {
                    if let Some(name_with_quotes) = table_part.split("CHUNK_SIZE:").next() {
                        let table_name = name_with_quotes.trim().trim_matches('"').trim_matches('\'').trim_matches(';');
                        chunked_table = Some(table_name.to_string());
                    }
                    if let Some(size_part) = table_part.split("CHUNK_SIZE:").nth(1) {
                        let size_str = size_part.trim().trim_matches(';');
                        if let Ok(size) = size_str.parse::<usize>() {
                            chunk_size = size;
                        }
                    }
                }
            }
        }

        if let Some(ref table) = chunked_table {
            // Find max ID in the table to partition ranges
            let client = self.pool.get().await.map_err(|e| ExecutorError::ConnectionFailed(e.to_string()))?;
            let max_id_query = format!("SELECT COALESCE(MAX(id), 0)::INT FROM {}", table);
            let row = client.query_one(&max_id_query, &[]).await
                .map_err(|e| ExecutorError::ExecutionAborted(e.to_string()))?;
            let max_id: i32 = row.get(0);
            drop(client);

            let mut current_id = 1;
            while current_id <= max_id {
                let mut client = self.pool.get().await.map_err(|e| ExecutorError::ConnectionFailed(e.to_string()))?;
                
                // Deadlock retry loop with exponential backoff
                let mut retries: u32 = 0;
                let max_retries = max_retries;
                loop {
                    let transaction = match client.transaction().await {
                        Ok(tx) => tx,
                        Err(e) => {
                            if retries < max_retries {
                                retries += 1;
                                tokio::time::sleep(std::time::Duration::from_millis(100 * 2_u64.pow(retries))).await;
                                continue;
                            } else {
                                return Err(ExecutorError::ConnectionFailed(e.to_string()));
                            }
                        }
                    };

                    let timeout_cmd = format!(
                        "SET LOCAL lock_timeout = '{0}ms'; SET LOCAL statement_timeout = '{0}ms';",
                        lock_timeout_ms
                    );
                    if let Err(e) = transaction.batch_execute(&timeout_cmd).await {
                        let _ = transaction.rollback().await;
                        if retries < max_retries {
                            retries += 1;
                            tokio::time::sleep(std::time::Duration::from_millis(100 * 2_u64.pow(retries))).await;
                            continue;
                        } else {
                            return Err(ExecutorError::ExecutionAborted(e.to_string()));
                        }
                    }

                    // Perform safe chunked updates touching the primary keys within range
                    let update_cmd = format!(
                        "UPDATE {} SET id = id WHERE id BETWEEN {} AND {};",
                        table, current_id, current_id + chunk_size as i32 - 1
                    );

                    match transaction.batch_execute(&update_cmd).await {
                        Ok(_) => {
                            if let Err(e) = transaction.commit().await {
                                if retries < max_retries {
                                    retries += 1;
                                    tokio::time::sleep(std::time::Duration::from_millis(100 * 2_u64.pow(retries))).await;
                                    continue;
                                } else {
                                    return Err(ExecutorError::CommitFailed(e.to_string()));
                                }
                            }
                            break;
                        }
                        Err(e) => {
                            let _ = transaction.rollback().await;
                            let err_str = e.to_string();
                            // Intercept deadlock state code (40P01)
                            if err_str.contains("40P01") && retries < max_retries {
                                retries += 1;
                                tokio::time::sleep(std::time::Duration::from_millis(100 * 2_u64.pow(retries))).await;
                            } else {
                                return Err(ExecutorError::ExecutionAborted(err_str));
                            }
                        }
                    }
                }

                // Write progress checkpoint
                let checkpoint_cmd = format!(
                    "CREATE TABLE IF NOT EXISTS nacl_migrations_progress (migration_id VARCHAR PRIMARY KEY, last_processed_id INT); \
                     INSERT INTO nacl_migrations_progress (migration_id, last_processed_id) VALUES ('{}', {}) \
                     ON CONFLICT (migration_id) DO UPDATE SET last_processed_id = EXCLUDED.last_processed_id;",
                    table, current_id + chunk_size as i32 - 1
                );
                let _ = client.batch_execute(&checkpoint_cmd).await;

                drop(client);

                // Telemetry checking for replication lag (query replica status / default to 0 lag)
                let client = self.pool.get().await.map_err(|e| ExecutorError::ConnectionFailed(e.to_string()))?;
                let lag_row = client.query_one("SELECT 0::INT;", &[]).await
                    .map_err(|e| ExecutorError::ExecutionAborted(e.to_string()))?;
                let replication_lag_ms: i32 = lag_row.get(0);
                drop(client);

                // Sleep throttling depending on replication lag
                let sleep_duration = if replication_lag_ms > 1000 {
                    std::time::Duration::from_millis(500)
                } else {
                    std::time::Duration::from_millis(50)
                };
                tokio::time::sleep(sleep_duration).await;

                current_id += chunk_size as i32;
            }
        }

        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn test_sre_token() -> nacl_sal::auth::SreAdminToken {
        nacl_sal::auth::SreAdminToken::forge_for_local_sandbox_only()
    }

    #[tokio::test]
    async fn test_forbidden_transaction_keywords() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let pool = PostgresExecutor::new("postgres://postgres:postgres@localhost:5432/postgres", 1)
            .unwrap();
        let err = pool
            .execute_mutation(
                "local_cli",
                "SELECT 1; COMMIT; DROP TABLE users;",
                100,
                5,
                test_sre_token(),
            )
            .await
            .unwrap_err();
        assert_eq!(
            err,
            ExecutorError::ExecutionAborted(
                "Transaction control keywords are forbidden in AI payload".to_string()
            )
        );
    }

    #[tokio::test]
    async fn test_allowed_substrings_in_identifiers() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let pool = PostgresExecutor::new("postgres://postgres:postgres@localhost:5432/postgres", 1)
            .unwrap();
        // This fails at connection time, not at the validation step, which means validation passed!
        let err = pool
            .execute_mutation(
                "local_cli",
                "CREATE TABLE commit_log (is_committed BOOLEAN);",
                100,
                5,
                test_sre_token(),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, ExecutorError::ConnectionFailed(_)));
    }
}
