use anyhow::Result;
use clap::Parser;
use rathole::{init_tracing, run, Cli};
use tokio::{signal, sync::broadcast};

fn main() -> Result<()> {
    let args = Cli::parse();

    // A Windows service must be dispatched from the main thread, before any
    // tokio runtime is created
    #[cfg(all(windows, feature = "service"))]
    if args.service_run {
        return rathole::service::run_windows_service(args);
    }

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    runtime.block_on(async_main(args))
}

async fn async_main(args: Cli) -> Result<()> {
    let (shutdown_tx, shutdown_rx) = broadcast::channel::<bool>(1);
    tokio::spawn(async move {
        if let Err(e) = signal::ctrl_c().await {
            // Something really weird happened. So just panic
            panic!("Failed to listen for the ctrl-c signal: {:?}", e);
        }

        if let Err(e) = shutdown_tx.send(true) {
            // shutdown signal must be catched and handle properly
            // `rx` must not be dropped
            panic!("Failed to send shutdown signal: {:?}", e);
        }
    });

    init_tracing();

    run(args, shutdown_rx).await
}
