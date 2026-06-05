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
        cfg.url = Some(dsn.to_string());
        cfg.manager = Some(ManagerConfig { recycling_method: RecyclingMethod::Clean });
        cfg.pool = Some(deadpool_postgres::PoolConfig::new(max_pool_size));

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
        let secure_dsn = secure_url;
        cfg.url = Some(secure_dsn);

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

        let tls_config = if std::env::var("NACL_LOCAL_DEV").unwrap_or_default() == "true" {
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

            let default_verifier =
                rustls::client::WebPkiServerVerifier::builder(std::sync::Arc::new(root_store))
                    .build()
                    .map_err(|e| e.to_string())?;
            rustls::ClientConfig::builder()
                .dangerous()
                .with_custom_certificate_verifier(std::sync::Arc::new(DummyVerifier(
                    default_verifier,
                )))
                .with_no_client_auth()
        } else {
            rustls::ClientConfig::builder().with_root_certificates(root_store).with_no_client_auth()
        };

        let connector = tokio_postgres_rustls::MakeRustlsConnect::new(tls_config);

        let pool = cfg
            .create_pool(Some(Runtime::Tokio1), connector)
            .map_err(|e| format!("Failed to initialize connection pool: {}", e))?;

        Ok(Self { pool })
    }

    #[must_use]
    pub const fn get_pool(&self) -> &Pool {
        &self.pool
    }
}

#[async_trait]
impl DdlExecutor for PostgresExecutor {
    async fn execute_mutation(
        &self,
        _tenant_id: &str,
        sql_block: &str,
        lock_timeout_ms: u32,
        _proof: nacl_sal::auth::SreAdminToken,
    ) -> Result<(), ExecutorError> {
        let dialect = PostgreSqlDialect {};
        let ast = Parser::parse_sql(&dialect, sql_block).map_err(|e| {
            ExecutorError::ExecutionAborted(format!("Failed to parse SQL payload: {}", e))
        })?;

        let tokens = sqlparser::tokenizer::Tokenizer::new(&dialect, sql_block)
            .tokenize()
            .unwrap_or_default();
        for window in tokens.windows(3) {
            if let [sqlparser::tokenizer::Token::Word(_), sqlparser::tokenizer::Token::Period, sqlparser::tokenizer::Token::Word(_)] =
                window
            {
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

        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_forbidden_transaction_keywords() {
        let pool = PostgresExecutor::new("postgres://postgres:postgres@localhost:5432/postgres", 1)
            .unwrap();
        let err = pool
            .execute_mutation("local_cli", "SELECT 1; COMMIT; DROP TABLE users;", 100)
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
        let pool = PostgresExecutor::new("postgres://postgres:postgres@localhost:5432/postgres", 1)
            .unwrap();
        // This fails at connection time, not at the validation step, which means validation passed!
        let err = pool
            .execute_mutation("local_cli", "CREATE TABLE commit_log (is_committed BOOLEAN);", 100)
            .await
            .unwrap_err();
        assert!(matches!(err, ExecutorError::ConnectionFailed(_)));
    }
}
