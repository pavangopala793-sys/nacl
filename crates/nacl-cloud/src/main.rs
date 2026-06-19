use std::net::SocketAddr;
use tokio::signal;
use tracing::{info, Level};
use tracing_subscriber::FmtSubscriber;
use tonic_health::server::health_reporter;
use tonic_health::ServingStatus;
use rand::Rng;

pub mod grpc_server;

async fn check_database_health(pool: &sqlx::PgPool) -> bool {
    matches!(
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            sqlx::query("SELECT 1").execute(pool)
        ).await,
        Ok(Ok(_))
    )
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    dotenvy::dotenv().ok();
    
    // Initialize structured JSON logging
    let _ = rustls::crypto::ring::default_provider().install_default();
    let subscriber = FmtSubscriber::builder().json().with_max_level(Level::INFO).finish();
    tracing::subscriber::set_global_default(subscriber)?;

    info!("Initializing nacl-cloud headless gRPC daemon...");

    let dsn = if let Ok(val) = std::env::var("DATABASE_URL") {
        val
    } else {
        if std::env::var("NACL_LOCAL_DEV").unwrap_or_default() != "true" {
            return Err("CRITICAL SECURITY ERROR: DATABASE_URL is required in production!".into());
        }
        "postgres://postgres:postgres@localhost:5432/postgres".to_string()
    };

    let sqlx_pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(50)
        .connect(&dsn)
        .await
        .map_err(|e| format!("CRITICAL: Failed to initialize sqlx pool: {e}"))?;

    // Determine gRPC port dynamically
    let grpc_port: u16 = std::env::var("GRPC_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(50051);
    let grpc_addr = SocketAddr::from(([0, 0, 0, 0], grpc_port));

    // Build the health reporter
    let (mut health_reporter, health_service) = health_reporter();
    
    // Process is alive (Liveness = SERVING)
    health_reporter
        .set_service_status("", ServingStatus::Serving)
        .await;

    // Service is NOT ready until first successful DB check (Readiness = NOT_SERVING)
    health_reporter
        .set_service_status("nacl.v1.EngineService", ServingStatus::NotServing)
        .await;

    // Spawn DB Health Checker Task
    let db_pool_for_health = sqlx_pool.clone();
    let mut health_reporter_clone = health_reporter.clone();
    tokio::spawn(async move {
        loop {
            if check_database_health(&db_pool_for_health).await {
                health_reporter_clone
                    .set_service_status("nacl.v1.EngineService", ServingStatus::Serving)
                    .await;
            } else {
                tracing::error!("Database health check failed. Setting readiness to NOT_SERVING");
                health_reporter_clone
                    .set_service_status("nacl.v1.EngineService", ServingStatus::NotServing)
                    .await;
            }
            
            let jitter_secs = rand::thread_rng().gen_range(8..13);
            tokio::time::sleep(std::time::Duration::from_secs(jitter_secs)).await;
        }
    });

    let grpc_service = grpc_server::NaclEngineServer::new(sqlx_pool.clone());
    let grpc_server = tonic::transport::Server::builder()
        .add_service(nacl_proto::v1::engine_service_server::EngineServiceServer::new(grpc_service))
        .add_service(health_service);

    // Setup OS shutdown signals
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

    info!("Starting standalone gRPC server on {}", grpc_addr);
    grpc_server
        .serve_with_shutdown(grpc_addr, shutdown_signal)
        .await?;

    info!("Draining database connection pool...");
    sqlx_pool.close().await;

    info!("Headless gRPC server shutdown completed cleanly.");
    Ok(())
}
