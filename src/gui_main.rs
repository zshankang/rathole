#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use anyhow::Result;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();

    // A Windows service must be dispatched from the main thread, before the GUI starts
    #[cfg(all(windows, feature = "service"))]
    if args.iter().any(|arg| arg == "--service-run") {
        let cli = <rathole::Cli as clap::Parser>::parse();
        return rathole::service::run_windows_service(cli);
    }

    // The GUI binary is used as a system service on the other platforms, where
    // it has to run without opening a window
    if args.iter().any(|arg| arg == "--headless") {
        return rathole::gui::run_headless();
    }

    rathole::gui::run()
}
