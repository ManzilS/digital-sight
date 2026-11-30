use std::net::SocketAddr;
use std::sync::Arc;

use sight_server::{build_router, resolve_models_dir, ServerConfig, SightEngine};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() {
    let config = ServerConfig::from_env();
    let models_dir = resolve_models_dir();
    let engine = match SightEngine::from_env() {
        Ok(engine) => Arc::new(engine),
        Err(err) => {
            eprintln!("failed to initialize AgentDigitalSight engine: {err}");
            std::process::exit(1);
        }
    };

    let addr = SocketAddr::from(([127, 0, 0, 1], config.port));
    let app = build_router(Arc::clone(&engine), config.clone());

    let listener = match TcpListener::bind(addr).await {
        Ok(listener) => listener,
        Err(err) => {
            eprintln!("failed to bind {addr}: {err}");
            std::process::exit(1);
        }
    };

    let health = engine.health().await;
    println!("AgentDigitalSight v2 (strict visual-only) listening on http://{addr}");
    println!("  Models dir: {}", models_dir.display());
    println!(
        "  Tier 1 backend: {} (detector_onnx={}, ocr_onnx={})",
        health.tier1.backend_name,
        health.tier1.detector_onnx_loaded,
        health.tier1.ocr_onnx_loaded
    );
    println!(
        "  Tier 2 VLM: {}",
        if health.tier2.configured {
            format!(
                "{} ({})",
                health.tier2.endpoint.as_deref().unwrap_or("configured"),
                health.tier2.model.as_deref().unwrap_or("unknown")
            )
        } else {
            String::from("disabled (set SIGHT_VLM_ENDPOINT to enable)")
        }
    );
    println!(
        "  Auth: {}",
        if config.token.is_some() {
            "bearer token enabled (SIGHT_TOKEN)"
        } else {
            "open loopback (set SIGHT_TOKEN to require Bearer auth)"
        }
    );
    println!("  Live Visual HUD: http://{addr}/");

    if let Err(err) = axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
    {
        eprintln!("server error: {err}");
        std::process::exit(1);
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
