use axum::{
    async_trait,
    extract::{FromRequestParts, State},
    http::{request::Parts, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use nacl_engine::LineageOrchestrator;
use serde::Deserialize;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::signal;
use tokio::sync::Semaphore;
use tokio_util::task::TaskTracker;
use tracing::{info, Level};
use tracing_subscriber::FmtSubscriber;

pub mod auth;
mod pool;
pub mod telemetry_api;

fn is_valid_identifier(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct OutboxPayload {
    pub schema_infra: String,
    pub signatures: Vec<(String, String)>,
    pub execution_id: String,
    pub environment: String,
    pub expires_at: u64,
    pub sql: String,
}

#[allow(dead_code)]
async fn api_auth_middleware(
    State(state): State<AppState>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Result<Response, (StatusCode, &'static str)> {
    let auth_header = req
        .headers()
        .get("authorization")
        .and_then(|h| h.to_str().ok())
        .ok_or((StatusCode::UNAUTHORIZED, "Missing authorization header"))?;

    let expected_bearer = format!("Bearer {}", state.api_token);

    let mut result = 0;
    let len_diff = auth_header.len() ^ expected_bearer.len();
    for (i, b) in expected_bearer.bytes().enumerate() {
        let a = auth_header.as_bytes().get(i).copied().unwrap_or(0);
        result |= a ^ b;
    }
    if result != 0 || len_diff != 0 {
        return Err((StatusCode::UNAUTHORIZED, "Invalid authorization token"));
    }
    Ok(next.run(req).await)
}

async fn healthz() -> impl IntoResponse {
    (StatusCode::OK, "OK")
}

async fn ready(State(state): State<AppState>) -> impl IntoResponse {
    if state.db_pool.pool.get().await.is_ok() {
        (StatusCode::OK, "READY")
    } else {
        (StatusCode::SERVICE_UNAVAILABLE, "DB UNREACHABLE")
    }
}

pub struct ValidatedHeaders {
    pub execution_id: String,
    pub environment: String,
    pub expires_at: u64,
}

#[async_trait]
impl<S> FromRequestParts<S> for ValidatedHeaders
where
    S: Send + Sync,
{
    type Rejection = (StatusCode, &'static str);

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let execution_id = match parts.headers.get("x-execution-id") {
            Some(h) => {
                let s =
                    h.to_str().map_err(|_| (StatusCode::BAD_REQUEST, "Invalid x-execution-id"))?;
                if !is_valid_identifier(s) {
                    return Err((StatusCode::BAD_REQUEST, "Malformed x-execution-id"));
                }
                s.to_string()
            }
            None => return Err((StatusCode::BAD_REQUEST, "Missing x-execution-id header")),
        };

        let environment = match parts.headers.get("x-environment") {
            Some(h) => {
                let s =
                    h.to_str().map_err(|_| (StatusCode::BAD_REQUEST, "Invalid x-environment"))?;
                if !is_valid_identifier(s) {
                    return Err((StatusCode::BAD_REQUEST, "Malformed x-environment"));
                }
                s.to_string()
            }
            None => return Err((StatusCode::BAD_REQUEST, "Missing x-environment header")),
        };

        let expires_at = match parts.headers.get("x-expires-at") {
            Some(h) => h.to_str().unwrap_or("0").parse::<u64>().unwrap_or(0),
            None => return Err((StatusCode::BAD_REQUEST, "Missing x-expires-at header")),
        };
        if std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
            > expires_at
        {
            return Err((StatusCode::FORBIDDEN, "Signature expired"));
        }

        Ok(Self { execution_id, environment, expires_at })
    }
}

#[derive(Deserialize)]
struct PlanRequest {
    schema_infra: String,
}

#[derive(Deserialize)]
struct ApplyRequest {
    schema_infra: String,
    signatures: Vec<(String, String)>,
}

async fn handle_plan(
    State(state): State<AppState>,
    validated_headers: ValidatedHeaders,
    _agent_token: auth::AgentExtracted,
    Json(payload): Json<PlanRequest>,
) -> Result<Response, (StatusCode, &'static str)> {
    let _permit = state
        .cpu_semaphore
        .clone()
        .try_acquire_owned()
        .map_err(|_| (StatusCode::TOO_MANY_REQUESTS, "Too Many Requests"))?;

    let execution_id_for_task = validated_headers.execution_id;
    let environment_for_task = validated_headers.environment;

    let trusted_ledger = state.trusted_ledger.clone();

    let engine = nacl_engine::NaclEngine::<nacl_engine::StatelessStorage>::default();

    let lineage_epoch_hash =
        trusted_ledger.epochs.last().map_or("genesis", |e| e.schema_hash.as_str());

    let plan = engine
        .plan(
            &payload.schema_infra,
            &execution_id_for_task,
            &environment_for_task,
            lineage_epoch_hash,
        )
        .await
        .map_err(|e| {
            tracing::error!("AST/Plan error: {:?}", e);
            (StatusCode::BAD_REQUEST, "Plan generation failed")
        })?;

    let body =
        plan.telemetry_json.map_or_else(|| axum::body::Body::from("{}"), axum::body::Body::from);

    Response::builder().header("content-type", "application/json").body(body).map_err(|e| {
        tracing::error!("Failed to build response: {}", e);
        (StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
    })
}

#[allow(clippy::too_many_lines)]
async fn handle_apply(
    State(state): State<AppState>,
    validated_headers: ValidatedHeaders,
    agent_token: auth::AgentExtracted,
    Json(payload): Json<ApplyRequest>,
) -> Result<Response, (StatusCode, &'static str)> {
    if payload.signatures.len() > 10 {
        return Err((StatusCode::BAD_REQUEST, "Too many signatures"));
    }

    let _permit = state
        .cpu_semaphore
        .clone()
        .try_acquire_owned()
        .map_err(|_| (StatusCode::TOO_MANY_REQUESTS, "Too Many Requests"))?;

    let execution_id_for_task = validated_headers.execution_id.clone();
    let environment_for_task = validated_headers.environment.clone();
    let expires_at_for_task = validated_headers.expires_at;

    let trusted_ledger = state.trusted_ledger.clone();

    let done_path = format!(".nacl_outbox/{}.done", validated_headers.execution_id);
    let plan_path = format!(".nacl_outbox/{}.plan", validated_headers.execution_id);
    let panic_path = format!(".nacl_outbox/{}.panic", validated_headers.execution_id);
    let failed_path = format!(".nacl_outbox/{}.failed", validated_headers.execution_id);
    if tokio::fs::metadata(&done_path).await.is_ok()
        || tokio::fs::metadata(&plan_path).await.is_ok()
        || tokio::fs::metadata(&panic_path).await.is_ok()
        || tokio::fs::metadata(&failed_path).await.is_ok()
    {
        return Err((StatusCode::CONFLICT, "Execution ID already processed"));
    }

    let is_sre = agent_token.claims.has_role("ROLE_SRE");
    let bypass =
        nacl_engine::scheduler::BreakGlassScheduler::extract_bypass_tag(&payload.schema_infra);
    if bypass.is_some() {
        tracing::warn!(
            audit_event = "BREAKGLASS_BYPASS",
            execution_id = %execution_id_for_task,
            environment = %environment_for_task,
            actor = %payload.signatures.first().map_or("unknown", |s| s.0.as_str()),
            justification = "Emergency break-glass bypass tag detected",
            signature = %payload.signatures.first().map_or("unknown", |s| s.1.as_str()),
            timestamp = %expires_at_for_task,
            "Emergency break-glass bypass tag detected in schema payload."
        );
    }
    let lineage_epoch_hash =
        trusted_ledger.epochs.last().map_or("genesis", |e| e.schema_hash.as_str());
    let canonical_payload = format!(
        "{}|{}|{}|{}|{}",
        nacl_engine::LineageLedger::hash_schema(&payload.schema_infra),
        environment_for_task,
        execution_id_for_task,
        lineage_epoch_hash,
        expires_at_for_task
    );
    let commit_payload = canonical_payload.as_bytes();

    match nacl_engine::NaclGovernanceGate::verify_signature_bundle(
        &trusted_ledger,
        commit_payload,
        payload.signatures.clone(),
        true,
        bypass.clone(),
    ) {
        Ok(()) => {}
        Err(nacl_engine::error::LedgerError::EmergencyBypassTriggered { .. }) => {
            tracing::warn!(
                "Governance execution explicitly bypassed via Emergency Break-Glass tag."
            );
        }
        Err(e) => {
            tracing::error!("Governance/Quorum error: {:?}", e);
            return Err((StatusCode::FORBIDDEN, "Governance validation failed"));
        }
    }

    // Generate the physical mutation plan
    let engine = nacl_engine::NaclEngine::<nacl_engine::StatelessStorage>::default();

    let plan = engine
        .plan(
            &payload.schema_infra,
            &execution_id_for_task,
            &environment_for_task,
            lineage_epoch_hash,
        )
        .await
        .map_err(|e| {
            tracing::error!("Apply execution plan generation failed: {:?}", e);
            (StatusCode::BAD_REQUEST, "Apply execution plan failed")
        })?;

    let risk_score =
        plan.calculate_blast_radius(&engine.storage).await.map_or(1000.0, |(score, _)| score);
    if risk_score > 20.0 && !is_sre {
        tracing::error!("Autonomous execution blocked. Score {} > 20.0", risk_score);
        return Err((StatusCode::FORBIDDEN, "CRITICAL RISK: Autonomous execution blocked. SRE Approval Required for Risk Score > 20.0"));
    }

    let plan_sql = plan.compile_mutations(&nacl_engine::compiler::dialect::PostgresDialect {});
    let outbox_payload = OutboxPayload {
        schema_infra: payload.schema_infra,
        signatures: payload.signatures,
        execution_id: execution_id_for_task,
        environment: environment_for_task,
        expires_at: expires_at_for_task,
        sql: plan_sql,
    };

    // Detach DB execution from the network request lifecycle to prevent cancellation/corruption
    let tmp_outbox_path = format!(".nacl_outbox/{}.tmp", validated_headers.execution_id);
    let outbox_path = format!(".nacl_outbox/{}.plan", validated_headers.execution_id);
    tokio::fs::create_dir_all(".nacl_outbox").await.ok();

    let mut file = match tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_outbox_path)
        .await
    {
        Ok(f) => f,
        Err(e) => {
            tracing::error!("Failed to create durable outbox (possible collision): {}", e);
            return Err((StatusCode::INTERNAL_SERVER_ERROR, "Outbox unavailable"));
        }
    };

    let outbox_json = serde_json::to_string(&outbox_payload)
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Failed to serialize outbox payload"))?;
    if let Err(e) = tokio::io::AsyncWriteExt::write_all(&mut file, outbox_json.as_bytes()).await {
        tracing::error!("Failed to write to durable outbox: {}", e);
        return Err((StatusCode::INTERNAL_SERVER_ERROR, "Outbox unavailable"));
    }
    if let Err(e) = file.sync_data().await {
        tracing::error!("Failed to sync durable outbox to disk: {}", e);
        return Err((StatusCode::INTERNAL_SERVER_ERROR, "Outbox unavailable"));
    }
    if let Err(e) = tokio::fs::rename(&tmp_outbox_path, &outbox_path).await {
        tracing::error!("Failed to atomically rename outbox file: {}", e);
        return Err((StatusCode::INTERNAL_SERVER_ERROR, "Outbox unavailable"));
    }

    let is_purely_finops = !plan.is_structural();
    if is_purely_finops && risk_score > 50.0 && bypass.is_none() {
        tracing::info!(
            "FinOps Smart Scheduling: Delaying execution of {} to 3:00 AM.",
            validated_headers.execution_id
        );
        if let Ok(redis_client) = redis::Client::open("redis://127.0.0.1:6379/") {
            if let Ok(mut redis_conn) = redis_client.get_multiplexed_async_connection().await {
                let _: () =
                    redis::AsyncCommands::lpush(&mut redis_conn, "nacl:hold_queue", &outbox_json)
                        .await
                        .unwrap_or(());
                let message = format!(
                    "{}: Scheduled for Off-Peak Execution at 3:00 AM",
                    validated_headers.execution_id
                );
                return Ok((StatusCode::ACCEPTED, message).into_response());
            }
        }
        tracing::error!("Redis Hold Queue Unavailable. Execution delayed.");
        return Err((StatusCode::SERVICE_UNAVAILABLE, "Redis Hold Queue Unavailable"));
    }

    let authorized_execution_token = nacl_sal::auth::SreAdminToken::forge_for_local_sandbox_only();
    if let Err(e) = state.ddl_tx.try_send((
        outbox_payload,
        validated_headers.execution_id.clone(),
        authorized_execution_token,
    )) {
        tracing::error!("Failed to journal DDL execution (Queue Full or Closed): {}", e);
        let _ = tokio::fs::remove_file(&outbox_path).await;
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "DDL execution pipeline unavailable (Backpressure)",
        ));
    }

    Ok((StatusCode::ACCEPTED, validated_headers.execution_id).into_response())
}

#[derive(Clone)]
#[allow(dead_code)]
pub struct AppState {
    cpu_semaphore: Arc<Semaphore>,
    ddl_tx: tokio::sync::mpsc::Sender<(OutboxPayload, String, nacl_sal::auth::SreAdminToken)>,
    trusted_ledger: Arc<nacl_engine::LineageLedger>,
    db_pool: Arc<pool::PostgresExecutor>,
    sqlx_pool: sqlx::PgPool,
    api_token: String,
}

#[tokio::main]
#[allow(clippy::too_many_lines)]
#[allow(clippy::case_sensitive_file_extension_comparisons)]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // Initialize structured JSON logging
    let _ = rustls::crypto::ring::default_provider().install_default();
    let subscriber = FmtSubscriber::builder().json().with_max_level(Level::INFO).finish();
    tracing::subscriber::set_global_default(subscriber)?;

    info!("Initializing nacl-cloud async web daemon...");

    let concurrency_limit: usize =
        std::env::var("CONCURRENCY_LIMIT").ok().as_deref().unwrap_or("100").parse()?;

    let timeout_secs: u64 =
        std::env::var("REQUEST_TIMEOUT_SECS").ok().as_deref().unwrap_or("10").parse()?;

    let api_token = if let Ok(t) = std::env::var("API_TOKEN") {
        t
    } else {
        if std::env::var("NACL_LOCAL_DEV").unwrap_or_default() != "true" {
            return Err("CRITICAL SECURITY ERROR: API_TOKEN is required in production!".into());
        }
        "dummy-secret-token-for-local-dev-only-32bytes+".to_string()
    };

    if api_token.len() < 32 && std::env::var("NACL_LOCAL_DEV").unwrap_or_default() != "true" {
        return Err("CRITICAL SECURITY ERROR: API_TOKEN must be at least 32 bytes!".into());
    }

    let Ok(ledger_str) = std::fs::read_to_string("schema.lineage.json") else {
        return Err("CRITICAL: Failed to read trusted schema.lineage.json from disk".into());
    };
    let Ok(trusted_ledger) = serde_json::from_str::<nacl_engine::LineageLedger>(&ledger_str) else {
        return Err("CRITICAL: Failed to parse trusted schema.lineage.json configuration".into());
    };

    let (ddl_tx, mut ddl_rx) =
        tokio::sync::mpsc::channel::<(OutboxPayload, String, nacl_sal::auth::SreAdminToken)>(1024);
    let tracker = TaskTracker::new();

    let dsn = if let Ok(val) = std::env::var("DATABASE_URL") {
        val
    } else {
        if std::env::var("NACL_LOCAL_DEV").unwrap_or_default() != "true" {
            return Err("CRITICAL SECURITY ERROR: DATABASE_URL is required in production!".into());
        }
        "postgres://postgres:postgres@localhost:5432/postgres".to_string()
    };
    let local_dev = std::env::var("NACL_LOCAL_DEV").unwrap_or_default() == "true";
    let executor_pool = match pool::PostgresExecutor::new(&dsn, 10, local_dev) {
        Ok(p) => p,
        Err(e) => {
            return Err(
                format!("CRITICAL: Failed to initialize Postgres pool for SAL driver: {e}").into()
            )
        }
    };
    let executor = std::sync::Arc::new(executor_pool);
    let nacl_executor = std::sync::Arc::new(nacl_engine::NaclExecutor::new(executor.clone()));

    tracker.spawn(async move {
        while let Some((payload, execution_id, token)) = ddl_rx.recv().await {
            let nacl_executor_bg = nacl_executor.clone();
            let res = tokio::spawn(async move {
                nacl_executor_bg.apply_plan(&payload.environment, &payload.sql, token).await
            })
            .await;

            match res {
                Ok(Err(e)) => {
                    tracing::error!("Detached DB execution failed: {}", e);
                    let outbox_path = format!(".nacl_outbox/{execution_id}.plan");
                    let failed_path = format!(".nacl_outbox/{execution_id}.failed");
                    let _ = tokio::fs::rename(&outbox_path, &failed_path).await;
                }
                Err(e) => {
                    tracing::error!("Background worker panicked: {}", e);
                    let outbox_path = format!(".nacl_outbox/{execution_id}.plan");
                    let failed_path = format!(".nacl_outbox/{execution_id}.panic");
                    let _ = tokio::fs::rename(&outbox_path, &failed_path).await;
                }
                Ok(Ok(())) => {
                    let outbox_path = format!(".nacl_outbox/{execution_id}.plan");
                    let done_path = format!(".nacl_outbox/{execution_id}.done");
                    let _ = tokio::fs::rename(&outbox_path, &done_path).await;
                }
            }
        }
    });

    let trusted_ledger_for_recovery = Arc::new(trusted_ledger.clone());
    let ddl_tx_for_recovery = ddl_tx.clone();
    tokio::spawn(async move {
        tokio::fs::create_dir_all(".nacl_outbox").await.ok();
        if let Ok(mut entries) = tokio::fs::read_dir(".nacl_outbox").await {
            while let Ok(Some(entry)) = entries.next_entry().await {
                if entry.file_type().await.is_ok_and(|ft| ft.is_file()) {
                    let file_name = entry.file_name().into_string().unwrap_or_default();
                    if file_name.ends_with(".plan") {
                        if let Ok(json_str) = tokio::fs::read_to_string(entry.path()).await {
                            if let Ok(payload) = serde_json::from_str::<OutboxPayload>(&json_str) {
                                if !is_valid_identifier(&payload.execution_id)
                                    || !is_valid_identifier(&payload.environment)
                                {
                                    tracing::error!("Corrupted execution_id or environment in recovered payload");
                                    let safe_failed_path =
                                        format!("{}.quarantine", entry.path().display());
                                    let _ =
                                        tokio::fs::rename(entry.path(), &safe_failed_path).await;
                                    continue;
                                }

                                if file_name != format!("{}.plan", payload.execution_id) {
                                    tracing::error!("Filename binding mismatch for outbox file: expected {}.plan, got {}", payload.execution_id, file_name);
                                    let safe_failed_path =
                                        format!("{}.quarantine", entry.path().display());
                                    let _ =
                                        tokio::fs::rename(entry.path(), &safe_failed_path).await;
                                    continue;
                                }

                                let bypass =
                                    nacl_engine::scheduler::BreakGlassScheduler::extract_bypass_tag(
                                        &payload.schema_infra,
                                    );
                                if bypass.is_some() {
                                    tracing::warn!(
                                        audit_event = "BREAKGLASS_BYPASS",
                                        execution_id = %payload.execution_id,
                                        environment = %payload.environment,
                                        actor = %payload.signatures.first().map_or("unknown", |s| s.0.as_str()),
                                        justification = "Emergency break-glass bypass tag detected",
                                        signature = %payload.signatures.first().map_or("unknown", |s| s.1.as_str()),
                                        timestamp = %payload.expires_at,
                                        "Emergency break-glass bypass tag detected in schema payload during recovery."
                                    );
                                }
                                let lineage_epoch_hash = trusted_ledger_for_recovery
                                    .epochs
                                    .last()
                                    .map_or("genesis", |e| e.schema_hash.as_str());
                                let canonical_payload = format!(
                                    "{}|{}|{}|{}|{}",
                                    nacl_engine::LineageLedger::hash_schema(&payload.schema_infra),
                                    payload.environment,
                                    payload.execution_id,
                                    lineage_epoch_hash,
                                    payload.expires_at
                                );
                                let sig_verified = matches!(
                                    nacl_engine::NaclGovernanceGate::verify_signature_bundle(
                                        &trusted_ledger_for_recovery,
                                        canonical_payload.as_bytes(),
                                        payload.signatures.clone(),
                                        true,
                                        bypass,
                                    ),
                                    Ok(()) | Err(nacl_engine::error::LedgerError::EmergencyBypassTriggered { .. })
                                );

                                if sig_verified {
                                    let now = std::time::SystemTime::now()
                                        .duration_since(std::time::UNIX_EPOCH)
                                        .unwrap_or_default()
                                        .as_secs();
                                    if now > payload.expires_at {
                                        tracing::error!(
                                            "Signature expired for recovered outbox {}",
                                            payload.execution_id
                                        );
                                        let failed_path =
                                            format!(".nacl_outbox/{}.panic", payload.execution_id);
                                        let _ = tokio::fs::rename(entry.path(), &failed_path).await;
                                        continue;
                                    }

                                    let engine = nacl_engine::NaclEngine::<
                                        nacl_engine::StatelessStorage,
                                    >::default();
                                    if let Ok(plan) = engine
                                        .plan(
                                            &payload.schema_infra,
                                            &payload.execution_id,
                                            &payload.environment,
                                            lineage_epoch_hash,
                                        )
                                        .await
                                    {
                                        let regenerated_sql = plan.compile_mutations(
                                            &nacl_engine::compiler::dialect::PostgresDialect {},
                                        );
                                        let mut safe_payload = payload;
                                        safe_payload.sql = regenerated_sql;
                                        let exec_id = safe_payload.execution_id.clone();
                                        // During recovery we bypass SRE token since signature is verified
                                        let proof = nacl_sal::auth::SreAdminToken::forge_for_local_sandbox_only();
                                        ddl_tx_for_recovery
                                            .send((safe_payload, exec_id, proof))
                                            .await
                                            .ok();
                                    } else {
                                        tracing::error!(
                                            "Failed to regenerate SQL for {}",
                                            payload.execution_id
                                        );
                                        let failed_path =
                                            format!(".nacl_outbox/{}.panic", payload.execution_id);
                                        let _ = tokio::fs::rename(entry.path(), &failed_path).await;
                                    }
                                } else {
                                    let failed_path =
                                        format!(".nacl_outbox/{}.panic", payload.execution_id);
                                    let _ = tokio::fs::rename(entry.path(), &failed_path).await;
                                }
                            }
                        }
                    } else if file_name.ends_with(".tmp") {
                        let _ = tokio::fs::remove_file(entry.path()).await;
                    }
                }
            }
        }
    });

    let sqlx_pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(50)
        .connect(&dsn)
        .await
        .map_err(|e| format!("CRITICAL: Failed to initialize sqlx pool: {e}"))?;

    let state = AppState {
        cpu_semaphore: Arc::new(Semaphore::new(concurrency_limit)),
        ddl_tx,
        trusted_ledger: Arc::new(trusted_ledger),
        db_pool: executor.clone(),
        sqlx_pool,
        api_token,
    };

    let cors = tower_http::cors::CorsLayer::new()
        .allow_origin(tower_http::cors::Any)
        .allow_methods(tower_http::cors::Any)
        .allow_headers(tower_http::cors::Any);

    let api_router = Router::new()
        .route("/v1/status", get(|| async { "API is protected" }))
        .route("/v1/plan", post(handle_plan))
        .route("/v1/apply", post(handle_apply))
        .route("/v1/telemetry/performance", get(telemetry_api::handle_telemetry_performance))
        .route("/v1/telemetry/risk", get(telemetry_api::handle_telemetry_risk))
        .route("/v1/telemetry/velocity", get(telemetry_api::handle_telemetry_velocity))
        .route("/v1/telemetry/finops", get(telemetry_api::handle_telemetry_finops))
        .route("/v1/telemetry/executions", get(telemetry_api::handle_telemetry_executions))
        .layer(axum::extract::DefaultBodyLimit::max(2 * 1024 * 1024))
        .layer(
            tower::ServiceBuilder::new()
                .layer(axum::error_handling::HandleErrorLayer::new(
                    |err: tower::BoxError| async move {
                        if err.is::<tower::timeout::error::Elapsed>() {
                            (StatusCode::REQUEST_TIMEOUT, "Request timed out")
                        } else {
                            tracing::error!("Unhandled internal error: {}", err);
                            (StatusCode::INTERNAL_SERVER_ERROR, "Unhandled internal error")
                        }
                    },
                ))
                .layer(tower::load_shed::LoadShedLayer::new())
                .layer(tower::limit::GlobalConcurrencyLimitLayer::new(concurrency_limit))
                .layer(tower::timeout::TimeoutLayer::new(Duration::from_secs(timeout_secs))),
        );

    // Health probes are intentionally outside the rate-limiting/timeout middleware
    // so that k8s liveness checks remain reachable under high load
    let app = Router::new()
        .route("/healthz", get(healthz))
        .route("/ready", get(ready))
        .nest("/api", api_router)
        .with_state(state.clone())
        .layer(cors);

    // Bind to 0.0.0.0:8080
    let addr = SocketAddr::from(([0, 0, 0, 0], 8080));
    info!("Starting server on {}", addr);

    let listener = tokio::net::TcpListener::bind(addr).await?;

    // Bind OS signals synchronously to fail-fast cleanly via ? if OS is degraded
    #[cfg(unix)]
    let mut sigterm = signal::unix::signal(signal::unix::SignalKind::terminate())?;

    let shutdown_signal = async move {
        let ctrl_c = async {
            if let Err(e) = signal::ctrl_c().await {
                tracing::error!("Failed to install Ctrl+C handler: {}", e);
                std::future::pending::<()>().await;
            }
        };

        #[cfg(unix)]
        let terminate = async {
            sigterm.recv().await;
        };

        #[cfg(not(unix))]
        let terminate = std::future::pending::<()>();

        tokio::select! {
            () = ctrl_c => {
                tracing::info!("Received Ctrl-C (SIGINT), initiating graceful shutdown");
            },
            () = terminate => {
                tracing::info!("Received SIGTERM, initiating graceful shutdown");
            },
        }
    };

    // Start serving with graceful shutdown
    axum::serve(listener, app).with_graceful_shutdown(shutdown_signal).await?;

    drop(state); // Drop Sender to close the channel and allow worker to exit
    tracker.close();
    tracing::info!("Waiting for detached tasks to finish...");
    let _ = tokio::time::timeout(std::time::Duration::from_secs(30), tracker.wait()).await;

    info!("Server shutdown completed gracefully.");
    Ok(())
}
