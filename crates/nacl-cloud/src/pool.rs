use async_trait::async_trait;
use deadpool_postgres::{Config, ManagerConfig, RecyclingMethod, Runtime};
use nacl_sal::executor::{DdlExecutor, ExecutorError};

pub struct PostgresExecutor {
    pub pool: deadpool_postgres::Pool,
}

impl PostgresExecutor {
    #[allow(clippy::too_many_lines)]
    pub fn new(dsn: &str, max_pool_size: usize, local_dev: bool) -> Result<Self, String> {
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
            eprintln!("Warning: Failed to parse {ignored} certificates");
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
        let tls_config = if local_dev {
            return Err("CRITICAL SECURITY ERROR: local_dev TLS bypass requires debug_assertions!"
                .to_string());
        } else {
            rustls::ClientConfig::builder().with_root_certificates(root_store).with_no_client_auth()
        };

        if local_dev {
            cfg.url = Some(dsn.to_string());
            let pool = cfg
                .create_pool(Some(Runtime::Tokio1), deadpool_postgres::tokio_postgres::NoTls)
                .map_err(|e| format!("Failed to initialize connection pool: {e}"))?;
            Ok(Self { pool })
        } else {
            let connector = tokio_postgres_rustls::MakeRustlsConnect::new(tls_config);
            let pool = cfg
                .create_pool(Some(Runtime::Tokio1), connector)
                .map_err(|e| format!("Failed to initialize connection pool: {e}"))?;
            Ok(Self { pool })
        }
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
        tenant_id: &str,
        sql_block: &str,
        lock_timeout_ms: u32,
        proof: nacl_sal::auth::SreAdminToken,
    ) -> Result<(), ExecutorError> {
        let _ = proof; // The presence of this ZST is mathematical proof of authorization.

        let dialect = sqlparser::dialect::PostgreSqlDialect {};
        let ast = sqlparser::parser::Parser::parse_sql(&dialect, sql_block).map_err(|e| {
            ExecutorError::ExecutionAborted(format!("Failed to parse SQL payload: {e}"))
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
                sqlparser::ast::Statement::Commit { .. }
                | sqlparser::ast::Statement::Rollback { .. }
                | sqlparser::ast::Statement::StartTransaction { .. }
                | sqlparser::ast::Statement::Set(_) => {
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
        transaction
            .execute("SELECT set_config('search_path', $1, true);", &[&tenant_id])
            .await
            .map_err(|e| {
                ExecutorError::ExecutionAborted(format!("Tenant context setup failed: {e}"))
            })?;

        let timeout_cmd = format!(
            "SET LOCAL lock_timeout = '{lock_timeout_ms}ms'; SET LOCAL statement_timeout = '{lock_timeout_ms}ms';"
        );
        transaction.batch_execute(&timeout_cmd).await.map_err(|e| {
            ExecutorError::ExecutionAborted(format!("Timeout configuration failed: {e}"))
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
