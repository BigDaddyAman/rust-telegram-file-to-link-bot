mod api;
mod app;
mod bot;
mod cache;
mod config;
mod db;

use anyhow::Result;
use app::state::State;
use bot::Bot;
use config::Config;
use tokio::{net::TcpListener, signal, task::JoinSet, time::timeout};
use tokio_util::sync::CancellationToken;

fn main() -> Result<()> {
    let config = Config::load()?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let result = runtime.block_on(run(config));
    runtime.shutdown_timeout(std::time::Duration::from_secs(2));
    result
}

async fn run(config: Config) -> Result<()> {
    let shutdown = shutdown_signal();
    tokio::pin!(shutdown);
    let startup = async move {
        let listener = TcpListener::bind(("0.0.0.0", config.port)).await?;
        let app = State::new(config).await?;
        let bot = Bot::connect(&app).await?;
        Ok::<_, anyhow::Error>((listener, app, bot))
    };
    let (listener, app, bot) = tokio::select! {
        biased;
        _ = &mut shutdown => return Ok(()),
        started = startup => started?,
    };
    let stop = CancellationToken::new();
    let mut services = JoinSet::<Result<()>>::new();
    let cleanup = app.clone().cleanup(stop.clone());
    services.spawn(async move {
        cleanup.await;
        Ok(())
    });
    let router = api::routes::router(app.clone())
        .into_make_service_with_connect_info::<std::net::SocketAddr>();
    let http_stop = stop.clone();
    services.spawn(async move {
        axum::serve(listener, router)
            .with_graceful_shutdown(http_stop.cancelled_owned())
            .await?;
        Ok(())
    });
    services.spawn(bot.run(app.clone(), stop.clone()));
    let mut result = tokio::select! {
        _ = &mut shutdown => Ok(()),
        Some(exit) = services.join_next() => exit.unwrap_or_else(|err| Err(err.into())),
    };
    app.queue.close();
    app.slots.close();
    stop.cancel();
    let grace = app.config.shutdown_grace;
    println!(
        "Stopping new uploads and draining transfers for up to {} seconds",
        grace.as_secs()
    );
    let drain = async {
        while let Some(exit) = services.join_next().await {
            if let Err(err) = exit.unwrap_or_else(|err| Err(err.into())) {
                eprintln!("Service stopped with an error: {err:#}");
                if result.is_ok() {
                    result = Err(err);
                }
            }
        }
        app.db.close().await;
    };
    if timeout(grace, drain).await.is_err() {
        eprintln!("Shutdown deadline reached. Cancelling remaining transfers.");
        services.abort_all();
    }
    result
}

async fn shutdown_signal() {
    #[cfg(unix)]
    if let Ok(mut terminate) = signal::unix::signal(signal::unix::SignalKind::terminate()) {
        tokio::select! {
            _ = signal::ctrl_c() => {}
            _ = terminate.recv() => {}
        }
        return;
    }
    let _ = signal::ctrl_c().await;
}
