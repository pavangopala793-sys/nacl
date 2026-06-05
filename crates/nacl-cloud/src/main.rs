use axum::{
    extract::{Request, State},
    http::StatusCode,
    middleware::{self, Next},
    response::Response,
    routing::get,
    Router,
};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::signal;
use tokio::sync::Semaphore;
use tracing::{info, Level};
use tracing_subscriber::FmtSubscriber;

async fn healthz() -> &'static str {
    "OK"
}

async fn ready() -> &'static str {
    "READY"
}

#[derive(Clone)]
struct AppState {
    semaphore: Arc<Semaphore>,
    request_timeout: Duration,
}

#[allow(clippy::significant_drop_tightening)]
#[allow(unused_variables)]
async fn global_limit_and_timeout(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Result<Response, (StatusCode, &'static str)> {
    let permit = state.semaphore.try_acquire().map_err(|e| match e {
        tokio::sync::TryAcquireError::NoPermits => {
            tracing::debug!("Concurrency limit reached");
            (StatusCode::TOO_MANY_REQUESTS, "Too Many Requests")
        }
        tokio::sync::TryAcquireError::Closed => {
            tracing::error!("Semaphore closed unexpectedly");
            (StatusCode::SERVICE_UNAVAILABLE, "Service Unavailable")
        }
    })?;

    let result = tokio::time::timeout(state.request_timeout, next.run(req)).await.map_err(|_| {
        tracing::warn!("Request timed out");
        (StatusCode::GATEWAY_TIMEOUT, "Gateway Timeout")
    });

    result
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // Initialize structured JSON logging
    let subscriber = FmtSubscriber::builder().json().with_max_level(Level::INFO).finish();
    tracing::subscriber::set_global_default(subscriber)?;

    info!("Initializing nacl-cloud async web daemon...");

    let concurrency_limit: usize =
        std::env::var("CONCURRENCY_LIMIT").ok().as_deref().unwrap_or("100").parse()?;

    let timeout_secs: u64 =
        std::env::var("REQUEST_TIMEOUT_SECS").ok().as_deref().unwrap_or("10").parse()?;

    let state = AppState {
        semaphore: Arc::new(Semaphore::new(concurrency_limit)),
        request_timeout: Duration::from_secs(timeout_secs),
    };

    let api_router = Router::new()
        .route("/v1/status", get(|| async { "API is protected" }))
        .layer(middleware::from_fn_with_state(state.clone(), global_limit_and_timeout));

    // Health probes are intentionally outside the rate-limiting/timeout middleware
    // so that k8s liveness checks remain reachable under high load
    let app = Router::new()
        .route("/healthz", get(healthz))
        .route("/ready", get(ready))
        .nest("/api", api_router);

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

    info!("Server shutdown completed gracefully.");
    Ok(())
}
