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
use tracing::{error, info, Level};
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
}

async fn global_limit_and_timeout(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Result<Response, (StatusCode, String)> {
    let result = tokio::time::timeout(Duration::from_secs(10), async {
        let _permit = state.semaphore.acquire().await.map_err(|e| {
            error!("Failed to acquire semaphore permit: {}", e);
            (StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error".to_string())
        })?;

        Ok(next.run(req).await)
    })
    .await;

    match result {
        Ok(Ok(response)) => Ok(response),
        Ok(Err(err)) => Err(err),
        Err(_) => Err((StatusCode::REQUEST_TIMEOUT, "Request timed out".to_string())),
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // Initialize structured JSON logging
    let subscriber = FmtSubscriber::builder().json().with_max_level(Level::INFO).finish();
    tracing::subscriber::set_global_default(subscriber)?;

    info!("Initializing nacl-cloud async web daemon...");

    let state = AppState { semaphore: Arc::new(Semaphore::new(100)) };

    let api_router = Router::new()
        .route("/v1/status", get(|| async { "API is protected" }))
        .layer(middleware::from_fn_with_state(state.clone(), global_limit_and_timeout));

    let app = Router::new()
        .route("/healthz", get(healthz))
        .route("/ready", get(ready))
        .nest("/api", api_router);

    // Bind to 0.0.0.0:8080
    let addr = SocketAddr::from(([0, 0, 0, 0], 8080));
    info!("Starting server on {}", addr);

    let listener = tokio::net::TcpListener::bind(addr).await?;

    // Start serving with graceful shutdown
    axum::serve(listener, app).with_graceful_shutdown(shutdown_signal()).await?;

    info!("Server shutdown completed gracefully.");
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) = signal::unix::signal(signal::unix::SignalKind::terminate()) {
            signal.recv().await;
        } else {
            std::future::pending::<()>().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {
            info!("Received Ctrl-C (SIGINT), initiating graceful shutdown");
        },
        () = terminate => {
            info!("Received SIGTERM, initiating graceful shutdown");
        },
    }
}
