//! A native GUI to configure and run the client
//!
//! It's built as a separate binary (`rathole-gui`) so that the server side and
//! the embedded builds don't need to pull in a windowing system.

use crate::config::{
    ClientConfig, ClientServiceConfig, Config, MaskedString, NoiseConfig, ServiceType, TcpConfig,
    TlsConfig, TransportConfig, TransportType, WebsocketConfig,
};
use crate::config_watcher::ConfigChange;
use anyhow::{anyhow, Context, Result};
use eframe::egui;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::{broadcast, mpsc};
use tracing::{field::Field, field::Visit, Event, Subscriber};
use tracing_subscriber::layer::{Context as LayerContext, SubscriberExt};
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::Layer;

const MAX_LOG_LINES: usize = 2000;
const SERVICE_NAME: &str = crate::service::DEFAULT_SERVICE_NAME;

const ACCENT: egui::Color32 = egui::Color32::from_rgb(79, 156, 249);
const GREEN: egui::Color32 = egui::Color32::from_rgb(62, 207, 142);
const RED: egui::Color32 = egui::Color32::from_rgb(242, 85, 90);
const AMBER: egui::Color32 = egui::Color32::from_rgb(245, 165, 36);
const MUTED: egui::Color32 = egui::Color32::from_rgb(139, 147, 167);
const TEXT: egui::Color32 = egui::Color32::from_rgb(230, 233, 239);
const BACKGROUND: egui::Color32 = egui::Color32::from_rgb(15, 17, 21);
const PANEL_BG: egui::Color32 = egui::Color32::from_rgb(23, 26, 33);
const CARD_BG: egui::Color32 = egui::Color32::from_rgb(29, 33, 42);
const BORDER: egui::Color32 = egui::Color32::from_rgb(38, 43, 54);

/// The entry point of `rathole-gui`
pub fn run() -> Result<()> {
    let config_path = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("client.toml"));

    let (log_tx, log_rx) = mpsc::unbounded_channel();
    init_logging(log_tx);

    let options = eframe::NativeOptions {
        initial_window_size: Some(egui::vec2(840.0, 600.0)),
        min_window_size: Some(egui::vec2(560.0, 400.0)),
        ..Default::default()
    };

    eframe::run_native(
        "rathole",
        options,
        Box::new(move |cc| Box::new(GuiApp::new(cc, config_path, log_rx))),
    )
    .map_err(|e| anyhow!("Failed to run the GUI: {}", e))
}

/// Run the client without opening a window. Used when the binary runs as a
/// system service
pub fn run_headless() -> Result<()> {
    let config_path = std::env::args()
        .skip(1)
        .find(|arg| !arg.starts_with("--"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("client.toml"));

    crate::init_tracing();

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .with_context(|| "Failed to start the runtime")?;

    runtime.block_on(async move {
        let (shutdown_tx, shutdown_rx) = broadcast::channel::<bool>(1);
        tokio::spawn(async move {
            let _ = tokio::signal::ctrl_c().await;
            let _ = shutdown_tx.send(true);
        });

        let args = crate::Cli {
            config_path: Some(config_path),
            client: true,
            ..Default::default()
        };

        crate::run(args, shutdown_rx).await
    })
}

fn init_logging(tx: mpsc::UnboundedSender<String>) {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::from("info"));

    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(LogLayer { tx })
        .try_init();
}

/// Forwards the tracing events to the GUI
struct LogLayer {
    tx: mpsc::UnboundedSender<String>,
}

impl<S: Subscriber> Layer<S> for LogLayer {
    fn on_event(&self, event: &Event<'_>, _ctx: LayerContext<'_, S>) {
        let mut message = String::new();
        event.record(&mut MessageVisitor(&mut message));

        let level = match *event.metadata().level() {
            tracing::Level::ERROR => "ERROR",
            tracing::Level::WARN => "WARN",
            tracing::Level::INFO => "INFO",
            tracing::Level::DEBUG => "DEBUG",
            tracing::Level::TRACE => "TRACE",
        };

        let _ = self.tx.send(format!(
            "{:<5} {} {}",
            level,
            event.metadata().target(),
            message
        ));
    }
}

struct MessageVisitor<'a>(&'a mut String);

impl Visit for MessageVisitor<'_> {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.0.push_str(value);
        } else {
            let _ = write!(self.0, " {}={}", field.name(), value);
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            let _ = write!(self.0, "{:?}", value);
        } else {
            let _ = write!(self.0, " {}={:?}", field.name(), value);
        }
    }
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Tab {
    Client,
    Services,
    Transport,
    Logs,
}

struct Status {
    message: String,
    error: bool,
}

struct Runner {
    shutdown_tx: broadcast::Sender<bool>,
    // Keeping the sender alive so that the update channel is never closed
    _update_tx: mpsc::Sender<ConfigChange>,
    handle: tokio::task::JoinHandle<Result<()>>,
}

pub struct GuiApp {
    config_path: String,
    form: ConfigForm,
    // The `[server]` block is preserved untouched, so that a unified config
    // file can be edited with the GUI as well
    server_block: Option<crate::config::ServerConfig>,
    runtime: tokio::runtime::Runtime,
    runner: Option<Runner>,
    logs: mpsc::UnboundedReceiver<String>,
    log_lines: Vec<String>,
    log_filter: String,
    log_auto_scroll: bool,
    status: Status,
    tab: Tab,
    // The index of the service that is about to be removed
    pending_remove: Option<usize>,
    // Whether the system service is installed
    service_installed: bool,
}

impl GuiApp {
    fn new(
        cc: &eframe::CreationContext<'_>,
        config_path: PathBuf,
        logs: mpsc::UnboundedReceiver<String>,
    ) -> GuiApp {
        configure_style(&cc.egui_ctx);
        GuiApp::new_inner(config_path, logs)
    }

    fn new_inner(config_path: PathBuf, logs: mpsc::UnboundedReceiver<String>) -> GuiApp {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("Failed to create the tokio runtime");

        let mut app = GuiApp {
            config_path: config_path.display().to_string(),
            form: ConfigForm::default(),
            server_block: None,
            runtime,
            runner: None,
            logs,
            log_lines: Vec::new(),
            log_filter: String::new(),
            log_auto_scroll: true,
            status: Status {
                message: String::new(),
                error: false,
            },
            tab: Tab::Client,
            pending_remove: None,
            service_installed: crate::service::is_installed(SERVICE_NAME),
        };

        app.load_config();
        app
    }

    fn set_status(&mut self, message: impl Into<String>, error: bool) {
        self.status = Status {
            message: message.into(),
            error,
        };
    }

    fn set_error(&mut self, e: anyhow::Error) {
        self.set_status(format!("{:#}", e), true);
    }

    fn load_config(&mut self) {
        let path = PathBuf::from(&self.config_path);
        let result = self.runtime.block_on(Config::from_file(&path));

        match result {
            Ok(config) => {
                self.server_block = config.server;
                match config.client {
                    Some(client) => {
                        self.form = ConfigForm::from(&client);
                        self.set_status(format!("Loaded {}", self.config_path), false);
                    }
                    None => {
                        self.form = ConfigForm::default();
                        self.set_status(
                            "The configuration has no `[client]` block. A new one will be created",
                            false,
                        );
                    }
                }
            }
            Err(e) => {
                if !path.exists() {
                    self.form = ConfigForm::default();
                    self.set_status(
                        format!(
                            "{} not found. Fill in the form and save it",
                            self.config_path
                        ),
                        false,
                    );
                } else {
                    self.set_error(e);
                }
            }
        }
    }

    fn build_config(&self) -> Result<Config> {
        Ok(Config {
            server: self.server_block.clone(),
            client: Some(self.form.to_client_config()?),
        })
    }

    fn save_config(&mut self) {
        let result = (|| -> Result<()> {
            let config = self.build_config()?;
            let content = toml::to_string_pretty(&config).with_context(|| "Failed to serialize")?;
            crate::config::Config::validate_str(&content)?;
            std::fs::write(&self.config_path, content)
                .with_context(|| format!("Failed to write {}", self.config_path))?;
            Ok(())
        })();

        match result {
            Ok(()) => self.set_status(format!("Saved {}", self.config_path), false),
            Err(e) => self.set_error(e),
        }
    }

    fn start_client(&mut self) {
        if self.runner.is_some() {
            return;
        }

        let config = match self.build_config() {
            Ok(c) => c,
            Err(e) => {
                self.set_error(e);
                return;
            }
        };

        if self.form.remote_addr.trim().is_empty() {
            self.set_status("`remote_addr` is not set", true);
            return;
        }

        let (shutdown_tx, shutdown_rx) = broadcast::channel::<bool>(1);
        let (update_tx, update_rx) = mpsc::channel::<ConfigChange>(1024);

        let handle = self
            .runtime
            .spawn(async move { crate::client::run_client(config, shutdown_rx, update_rx).await });

        self.runner = Some(Runner {
            shutdown_tx,
            _update_tx: update_tx,
            handle,
        });
        self.set_status("Client started", false);
    }

    fn stop_client(&mut self) {
        if let Some(runner) = self.runner.take() {
            let _ = runner.shutdown_tx.send(true);
            self.set_status("Client stopped", false);
        }
    }

    fn poll_runner(&mut self) {
        if let Some(runner) = &self.runner {
            if runner.handle.is_finished() {
                self.runner = None;
                self.set_status("The client exited. Check the logs", true);
            }
        }
    }

    fn poll_logs(&mut self) {
        while let Ok(line) = self.logs.try_recv() {
            self.log_lines.push(line);
        }

        if self.log_lines.len() > MAX_LOG_LINES {
            let extra = self.log_lines.len() - MAX_LOG_LINES;
            self.log_lines.drain(0..extra);
        }
    }

    fn top_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("top")
            .frame(
                egui::Frame::none()
                    .fill(PANEL_BG)
                    .inner_margin(egui::Margin::symmetric(12.0, 7.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("rathole").size(15.0).strong());
                    ui.label(egui::RichText::new("client").size(11.5).color(MUTED));
                    ui.add_space(4.0);
                    self.status_pill(ui);

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.runner.is_some() {
                            if primary(ui, "Stop").clicked() {
                                self.stop_client();
                            }
                            if secondary(ui, "Restart")
                                .on_hover_text("Restart the client with the current form")
                                .clicked()
                            {
                                self.restart_client();
                            }
                        } else if primary(ui, "Start")
                            .on_hover_text("Start the client (Ctrl+Enter)")
                            .clicked()
                        {
                            self.start_client();
                        }

                        if secondary(ui, "Save")
                            .on_hover_text("Write the configuration file (Ctrl+S)")
                            .clicked()
                        {
                            self.save_config();
                        }

                        if secondary(ui, "Reload")
                            .on_hover_text("Reload the configuration file (Ctrl+R)")
                            .clicked()
                        {
                            self.load_config();
                        }

                        if self.service_installed {
                            if secondary(ui, "Uninstall service")
                                .on_hover_text(
                                    "Stop and remove the system service. Requires administrator privileges",
                                )
                                .clicked()
                            {
                                self.uninstall_service();
                            }
                        } else if secondary(ui, "Install service")
                            .on_hover_text(
                                "Install rathole as a system service that starts on boot. Requires administrator privileges",
                            )
                            .clicked()
                        {
                            self.install_service();
                        }
                    });
                });

                ui.add_space(3.0);
                ui.horizontal(|ui| {
                    ui.label(field_label("Config"));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.config_path)
                            .desired_width(300.0)
                            .font(egui::TextStyle::Monospace)
                            .hint_text("client.toml"),
                    );
                });
            });
    }

    fn status_pill(&self, ui: &mut egui::Ui) {
        let (color, text) = if self.runner.is_some() {
            (GREEN, "running")
        } else {
            (MUTED, "stopped")
        };

        egui::Frame::none()
            .fill(color.gamma_multiply(0.14))
            .rounding(egui::Rounding::same(999.0))
            .inner_margin(egui::Margin::symmetric(8.0, 2.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("●").size(8.0).color(color));
                    ui.label(egui::RichText::new(text).size(11.0).color(color));
                });
            });
    }

    fn tabs(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("tabs")
            .frame(
                egui::Frame::none()
                    .fill(PANEL_BG)
                    .inner_margin(egui::Margin::symmetric(8.0, 0.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.add_space(4.0);
                    for (tab, label) in [
                        (Tab::Client, "Client"),
                        (Tab::Services, "Services"),
                        (Tab::Transport, "Transport"),
                        (Tab::Logs, "Logs"),
                    ] {
                        let selected = self.tab == tab;
                        let text = egui::RichText::new(label)
                            .size(13.0)
                            .color(if selected { ACCENT } else { MUTED });

                        if ui.add(egui::SelectableLabel::new(selected, text)).clicked() {
                            self.tab = tab;
                        }
                    }
                });
            });
    }

    fn status_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("status")
            .frame(
                egui::Frame::none()
                    .fill(PANEL_BG)
                    .inner_margin(egui::Margin::symmetric(12.0, 5.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let color = if self.status.error { RED } else { MUTED };
                    ui.label(egui::RichText::new(&self.status.message).size(11.5).color(color));

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new(concat!("v", env!("CARGO_PKG_VERSION")))
                                .size(11.0)
                                .color(MUTED),
                        );
                    });
                });
            });
    }

    fn client_tab(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                section(ui, "CONNECTION", |ui| {
                    egui::Grid::new("client-connection")
                        .num_columns(2)
                        .spacing([12.0, 7.0])
                        .show(ui, |ui| {
                            ui.label(field_label("Remote address"));
                            ui.add(
                                egui::TextEdit::singleline(&mut self.form.remote_addr)
                                    .desired_width(260.0)
                                    .hint_text("example.com:2333"),
                            );
                            ui.end_row();

                            ui.label(field_label("Default token"));
                            ui.add(
                                egui::TextEdit::singleline(&mut self.form.default_token)
                                    .desired_width(260.0)
                                    .password(true),
                            );
                            ui.end_row();
                        });
                });

                ui.add_space(8.0);

                section(ui, "BEHAVIOUR", |ui| {
                    egui::Grid::new("client-behaviour")
                        .num_columns(2)
                        .spacing([12.0, 7.0])
                        .show(ui, |ui| {
                            ui.label(field_label("Heartbeat timeout (s)"));
                            ui.add(
                                egui::TextEdit::singleline(&mut self.form.heartbeat_timeout)
                                    .desired_width(90.0)
                                    .hint_text("40"),
                            );
                            ui.end_row();

                            ui.label(field_label("Retry interval (s)"));
                            ui.add(
                                egui::TextEdit::singleline(&mut self.form.retry_interval)
                                    .desired_width(90.0)
                                    .hint_text("1"),
                            );
                            ui.end_row();

                            ui.label(field_label("Prefer IPv6"));
                            option_bool(ui, "prefer-ipv6", &mut self.form.prefer_ipv6);
                            ui.end_row();
                        });
                });

                ui.add_space(8.0);
                ui.label(
                    egui::RichText::new(
                        "The changes are applied when the client is restarted. Press Save to write the configuration file.",
                    )
                    .size(11.0)
                    .color(MUTED),
                );
            });
    }

    fn services_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Services").size(14.0).strong());
            ui.label(
                egui::RichText::new(self.form.services.len().to_string())
                    .size(11.0)
                    .color(MUTED),
            );

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if primary(ui, "+ Add service").clicked() {
                    self.form.services.push(ServiceForm::default());
                }
            });
        });
        ui.label(
            egui::RichText::new("The name must be identical to the one in the server configuration")
                .size(11.0)
                .color(MUTED),
        );
        ui.add_space(8.0);

        if self.form.services.is_empty() {
            ui.add_space(24.0);
            ui.vertical_centered(|ui| {
                ui.label(egui::RichText::new("No services yet").size(12.5).color(MUTED));
                ui.label(
                    egui::RichText::new("Click \"+ Add service\" to forward a local port")
                        .size(11.0)
                        .color(MUTED),
                );
            });
            return;
        }

        let mut remove = None;

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (i, service) in self.form.services.iter_mut().enumerate() {
                    card(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut service.name)
                                    .desired_width(160.0)
                                    .hint_text("name"),
                            );

                            egui::ComboBox::from_id_source(format!("service-type-{}", i))
                                .selected_text(match service.service_type {
                                    ServiceType::Tcp => "tcp",
                                    ServiceType::Udp => "udp",
                                })
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut service.service_type,
                                        ServiceType::Tcp,
                                        "tcp",
                                    );
                                    ui.selectable_value(
                                        &mut service.service_type,
                                        ServiceType::Udp,
                                        "udp",
                                    );
                                });

                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if danger(ui, "Remove").clicked() {
                                        remove = Some(i);
                                    }
                                },
                            );
                        });

                        ui.add_space(4.0);

                        egui::Grid::new(format!("service-grid-{}", i))
                            .num_columns(2)
                            .spacing([12.0, 6.0])
                            .show(ui, |ui| {
                                ui.label(field_label("Local address"));
                                ui.add(
                                    egui::TextEdit::singleline(&mut service.local_addr)
                                        .desired_width(200.0)
                                        .hint_text("127.0.0.1:22"),
                                );
                                ui.end_row();

                                ui.label(field_label("Token"));
                                ui.add(
                                    egui::TextEdit::singleline(&mut service.token)
                                        .desired_width(200.0)
                                        .password(true)
                                        .hint_text("inherits the default token if empty"),
                                );
                                ui.end_row();

                                ui.label(field_label("Retry interval (s)"));
                                ui.add(
                                    egui::TextEdit::singleline(&mut service.retry_interval)
                                        .desired_width(90.0)
                                        .hint_text("inherit"),
                                );
                                ui.end_row();

                                ui.label(field_label("TCP nodelay"));
                                option_bool(ui, &format!("nodelay-{}", i), &mut service.nodelay);
                                ui.end_row();

                                ui.label(field_label("Prefer IPv6"));
                                ui.checkbox(&mut service.prefer_ipv6, "");
                                ui.end_row();
                            });
                    });
                    ui.add_space(6.0);
                }
            });

        if let Some(i) = remove {
            self.pending_remove = Some(i);
        }
    }

    fn transport_tab(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let t = &mut self.form.transport;

                section(ui, "TRANSPORT", |ui| {
                    ui.horizontal(|ui| {
                        ui.label(field_label("Type"));
                        egui::ComboBox::from_id_source("transport-type")
                            .selected_text(transport_type_str(t.transport_type))
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut t.transport_type,
                                    TransportType::Tcp,
                                    "tcp",
                                );
                                ui.selectable_value(
                                    &mut t.transport_type,
                                    TransportType::Tls,
                                    "tls",
                                );
                                ui.selectable_value(
                                    &mut t.transport_type,
                                    TransportType::Noise,
                                    "noise",
                                );
                                ui.selectable_value(
                                    &mut t.transport_type,
                                    TransportType::Websocket,
                                    "websocket",
                                );
                            });
                    });
                });

                ui.add_space(8.0);

                section(ui, "TCP", |ui| {
                    egui::Grid::new("tcp-grid")
                        .num_columns(2)
                        .spacing([12.0, 6.0])
                        .show(ui, |ui| {
                            ui.label(field_label("TCP nodelay"));
                            ui.checkbox(&mut t.tcp_nodelay, "");
                            ui.end_row();

                            ui.label(field_label("Keepalive (s)"));
                            ui.add(
                                egui::TextEdit::singleline(&mut t.tcp_keepalive_secs)
                                    .desired_width(90.0),
                            );
                            ui.end_row();

                            ui.label(field_label("Keepalive interval (s)"));
                            ui.add(
                                egui::TextEdit::singleline(&mut t.tcp_keepalive_interval)
                                    .desired_width(90.0),
                            );
                            ui.end_row();

                            ui.label(field_label("Proxy"));
                            ui.add(
                                egui::TextEdit::singleline(&mut t.tcp_proxy)
                                    .desired_width(300.0)
                                    .hint_text("socks5://user:passwd@127.0.0.1:1080"),
                            );
                            ui.end_row();
                        });
                });

                match t.transport_type {
                    TransportType::Tls => {
                        ui.add_space(8.0);
                        section(ui, "TLS", |ui| {
                            egui::Grid::new("tls-grid")
                                .num_columns(2)
                                .spacing([12.0, 6.0])
                                .show(ui, |ui| {
                                    ui.label(field_label("Trusted root"));
                                    ui.add(
                                        egui::TextEdit::singleline(&mut t.tls_trusted_root)
                                            .desired_width(300.0)
                                            .hint_text("ca.pem"),
                                    );
                                    ui.end_row();

                                    ui.label(field_label("Hostname"));
                                    ui.add(
                                        egui::TextEdit::singleline(&mut t.tls_hostname)
                                            .desired_width(300.0)
                                            .hint_text("falls back to `remote_addr`"),
                                    );
                                    ui.end_row();
                                });
                        });
                    }
                    TransportType::Noise => {
                        ui.add_space(8.0);
                        section(ui, "NOISE", |ui| {
                            egui::Grid::new("noise-grid")
                                .num_columns(2)
                                .spacing([12.0, 6.0])
                                .show(ui, |ui| {
                                    ui.label(field_label("Pattern"));
                                    ui.add(
                                        egui::TextEdit::singleline(&mut t.noise_pattern)
                                            .desired_width(300.0),
                                    );
                                    ui.end_row();

                                    ui.label(field_label("Local private key"));
                                    ui.add(
                                        egui::TextEdit::singleline(&mut t.noise_local_private_key)
                                            .desired_width(300.0)
                                            .password(true),
                                    );
                                    ui.end_row();

                                    ui.label(field_label("Remote public key"));
                                    ui.add(
                                        egui::TextEdit::singleline(&mut t.noise_remote_public_key)
                                            .desired_width(300.0),
                                    );
                                    ui.end_row();
                                });
                        });
                    }
                    TransportType::Websocket => {
                        ui.add_space(8.0);
                        section(ui, "WEBSOCKET", |ui| {
                            ui.checkbox(&mut t.websocket_tls, "Use the TLS settings above");
                        });
                    }
                    TransportType::Tcp => {}
                }
            });
    }

    fn logs_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Logs").size(14.0).strong());
            ui.label(
                egui::RichText::new(format!("{} lines", self.log_lines.len()))
                    .size(11.0)
                    .color(MUTED),
            );

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if secondary(ui, "Clear").clicked() {
                    self.log_lines.clear();
                }
                ui.checkbox(
                    &mut self.log_auto_scroll,
                    egui::RichText::new("Auto scroll").size(11.5),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut self.log_filter)
                        .desired_width(140.0)
                        .hint_text("filter"),
                );
            });
        });
        ui.add_space(6.0);

        let filter = self.log_filter.to_lowercase();

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .stick_to_bottom(self.log_auto_scroll)
            .show(ui, |ui| {
                if self.log_lines.is_empty() {
                    ui.add_space(12.0);
                    ui.label(
                        egui::RichText::new("No logs yet. Start the client to see them here.")
                            .size(11.5)
                            .color(MUTED),
                    );
                    return;
                }

                for line in &self.log_lines {
                    if !filter.is_empty() && !line.to_lowercase().contains(&filter) {
                        continue;
                    }

                    let color = if line.starts_with("ERROR") {
                        RED
                    } else if line.starts_with("WARN") {
                        AMBER
                    } else if line.starts_with("DEBUG") || line.starts_with("TRACE") {
                        MUTED
                    } else {
                        TEXT
                    };

                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(line.as_str())
                                .monospace()
                                .size(11.0)
                                .color(color),
                        )
                        .wrap(true),
                    );
                }
            });
    }

    fn confirm_remove(&mut self, ctx: &egui::Context) {
        let Some(index) = self.pending_remove else {
            return;
        };

        let name = self
            .form
            .services
            .get(index)
            .map(|s| s.name.clone())
            .unwrap_or_default();

        let mut open = true;
        let mut remove = false;
        let mut cancel = false;

        egui::Window::new("Remove service")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.label(format!("Remove the service \"{}\"?", name));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if danger(ui, "Remove").clicked() {
                        remove = true;
                    }
                    if secondary(ui, "Cancel").clicked() {
                        cancel = true;
                    }
                });
            });

        if remove {
            if index < self.form.services.len() {
                self.form.services.remove(index);
            }
            self.pending_remove = None;
        } else if cancel || !open {
            self.pending_remove = None;
        }
    }

    fn restart_client(&mut self) {
        self.stop_client();
        self.start_client();
    }

    fn install_service(&mut self) {
        // Save first, so that the service runs with the current form
        self.save_config();
        if self.status.error {
            return;
        }

        match crate::service::install_gui(Path::new(&self.config_path), SERVICE_NAME) {
            Ok(()) => {
                self.service_installed = true;
                self.set_status("Service installed. It will start on boot", false);
            }
            Err(e) => self.set_error(e),
        }
    }

    fn uninstall_service(&mut self) {
        match crate::service::uninstall(SERVICE_NAME) {
            Ok(()) => {
                self.service_installed = false;
                self.set_status("Service uninstalled", false);
            }
            Err(e) => self.set_error(e),
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::S)) {
            self.save_config();
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::R)) {
            self.load_config();
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter)) {
            if self.runner.is_some() {
                self.stop_client();
            } else {
                self.start_client();
            }
        }
    }
}

impl eframe::App for GuiApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.request_repaint_after(Duration::from_millis(250));

        self.poll_logs();
        self.poll_runner();
        self.handle_shortcuts(ctx);

        self.top_bar(ctx);
        self.tabs(ctx);
        self.status_bar(ctx);

        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(BACKGROUND)
                    .inner_margin(egui::Margin::same(12.0)),
            )
            .show(ctx, |ui| match self.tab {
                Tab::Client => self.client_tab(ui),
                Tab::Services => self.services_tab(ui),
                Tab::Transport => self.transport_tab(ui),
                Tab::Logs => self.logs_tab(ui),
            });

        self.confirm_remove(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some(runner) = self.runner.take() {
            let _ = runner.shutdown_tx.send(true);
        }
    }
}

/// A compact button with the accent color
fn primary(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(
        egui::Button::new(
            egui::RichText::new(text)
                .color(egui::Color32::WHITE)
                .size(13.0)
                .strong(),
        )
        .fill(ACCENT)
        .rounding(egui::Rounding::same(6.0)),
    )
}

fn secondary(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(
        egui::Button::new(egui::RichText::new(text).color(TEXT).size(13.0))
            .fill(CARD_BG)
            .rounding(egui::Rounding::same(6.0)),
    )
}

fn danger(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(
        egui::Button::new(egui::RichText::new(text).color(RED).size(12.5))
            .fill(CARD_BG)
            .rounding(egui::Rounding::same(6.0)),
    )
}

fn field_label(text: &str) -> egui::RichText {
    egui::RichText::new(text).size(11.5).color(MUTED)
}

/// A titled card that spans the available width
fn section<R>(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::none()
        .fill(PANEL_BG)
        .rounding(egui::Rounding::same(8.0))
        .stroke(egui::Stroke::new(1.0, BORDER))
        .inner_margin(egui::Margin::same(10.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(egui::RichText::new(title).size(10.0).strong().color(MUTED));
            ui.add_space(5.0);
            add(ui)
        })
        .inner
}

/// An untitled card that spans the available width
fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::none()
        .fill(CARD_BG)
        .rounding(egui::Rounding::same(8.0))
        .stroke(egui::Stroke::new(1.0, BORDER))
        .inner_margin(egui::Margin::same(9.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// Use compact fonts and a dark palette that matches the web management UI
fn configure_style(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();

    style.text_styles = [
        (egui::TextStyle::Heading, egui::FontId::proportional(14.5)),
        (egui::TextStyle::Body, egui::FontId::proportional(12.0)),
        (egui::TextStyle::Button, egui::FontId::proportional(12.0)),
        (egui::TextStyle::Small, egui::FontId::proportional(10.5)),
        (egui::TextStyle::Monospace, egui::FontId::monospace(10.5)),
    ]
    .into();

    style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    style.spacing.button_padding = egui::vec2(14.0, 6.0);
    style.spacing.interact_size = egui::vec2(40.0, 24.0);
    style.spacing.indent = 14.0;

    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BACKGROUND;
    visuals.window_fill = PANEL_BG;
    visuals.extreme_bg_color = egui::Color32::from_rgb(11, 13, 17);
    visuals.faint_bg_color = CARD_BG;
    visuals.hyperlink_color = ACCENT;
    visuals.selection.bg_fill = ACCENT.gamma_multiply(0.35);
    visuals.selection.stroke = egui::Stroke::new(1.0, ACCENT);

    for widget in [
        &mut visuals.widgets.noninteractive,
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        widget.rounding = egui::Rounding::same(6.0);
    }

    visuals.widgets.noninteractive.bg_fill = PANEL_BG;
    visuals.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, BORDER);
    visuals.widgets.inactive.bg_fill = CARD_BG;
    visuals.widgets.inactive.weak_bg_fill = CARD_BG;
    visuals.widgets.hovered.bg_fill = BORDER;
    visuals.widgets.hovered.weak_bg_fill = BORDER;
    visuals.widgets.active.bg_fill = ACCENT;
    visuals.widgets.active.weak_bg_fill = ACCENT;
    visuals.widgets.active.fg_stroke = egui::Stroke::new(1.0, egui::Color32::WHITE);

    style.visuals = visuals;

    ctx.set_style(style);
}

fn transport_type_str(t: TransportType) -> &'static str {
    match t {
        TransportType::Tcp => "tcp",
        TransportType::Tls => "tls",
        TransportType::Noise => "noise",
        TransportType::Websocket => "websocket",
    }
}

fn option_bool(ui: &mut egui::Ui, id: &str, value: &mut Option<bool>) {
    egui::ComboBox::from_id_source(id)
        .selected_text(match value {
            None => "default",
            Some(true) => "true",
            Some(false) => "false",
        })
        .show_ui(ui, |ui| {
            ui.selectable_value(value, None, "default");
            ui.selectable_value(value, Some(true), "true");
            ui.selectable_value(value, Some(false), "false");
        });
}

fn parse_u64(value: &str, field: &str) -> Result<u64> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(0);
    }

    value
        .parse()
        .with_context(|| format!("`{}` must be a non-negative integer", field))
}

fn parse_optional_u64(value: &str, field: &str) -> Result<Option<u64>> {
    if value.trim().is_empty() {
        Ok(None)
    } else {
        Ok(Some(parse_u64(value, field)?))
    }
}

struct ConfigForm {
    remote_addr: String,
    default_token: String,
    prefer_ipv6: Option<bool>,
    heartbeat_timeout: String,
    retry_interval: String,
    transport: TransportForm,
    services: Vec<ServiceForm>,
}

impl Default for ConfigForm {
    fn default() -> ConfigForm {
        ConfigForm {
            remote_addr: String::new(),
            default_token: String::new(),
            prefer_ipv6: None,
            heartbeat_timeout: "40".to_owned(),
            retry_interval: "1".to_owned(),
            transport: TransportForm::default(),
            services: Vec::new(),
        }
    }
}

impl From<&ClientConfig> for ConfigForm {
    fn from(c: &ClientConfig) -> ConfigForm {
        ConfigForm {
            remote_addr: c.remote_addr.clone(),
            default_token: c
                .default_token
                .as_ref()
                .map(|t| t.expose().to_owned())
                .unwrap_or_default(),
            prefer_ipv6: c.prefer_ipv6,
            heartbeat_timeout: c.heartbeat_timeout.to_string(),
            retry_interval: c.retry_interval.to_string(),
            transport: TransportForm::from(&c.transport),
            services: {
                let mut v: Vec<ServiceForm> = c.services.values().map(ServiceForm::from).collect();
                v.sort_by(|a, b| a.name.cmp(&b.name));
                v
            },
        }
    }
}

impl ConfigForm {
    fn to_client_config(&self) -> Result<ClientConfig> {
        let mut services = HashMap::new();
        for s in &self.services {
            let name = s.name.trim();
            if name.is_empty() {
                return Err(anyhow!("A service has an empty name"));
            }
            if services.contains_key(name) {
                return Err(anyhow!("Duplicated service name `{}`", name));
            }

            services.insert(name.to_owned(), s.to_config()?);
        }

        Ok(ClientConfig {
            remote_addr: self.remote_addr.trim().to_owned(),
            default_token: non_empty(&self.default_token).map(MaskedString::from),
            prefer_ipv6: self.prefer_ipv6,
            services,
            transport: self.transport.to_config()?,
            heartbeat_timeout: parse_u64(&self.heartbeat_timeout, "heartbeat_timeout")?,
            retry_interval: parse_u64(&self.retry_interval, "retry_interval")?,
        })
    }
}

struct TransportForm {
    transport_type: TransportType,
    tcp_nodelay: bool,
    tcp_keepalive_secs: String,
    tcp_keepalive_interval: String,
    tcp_proxy: String,
    tls_hostname: String,
    tls_trusted_root: String,
    tls_pkcs12: String,
    tls_pkcs12_password: String,
    noise_pattern: String,
    noise_local_private_key: String,
    noise_remote_public_key: String,
    websocket_tls: bool,
}

impl Default for TransportForm {
    fn default() -> TransportForm {
        TransportForm {
            transport_type: TransportType::Tcp,
            tcp_nodelay: true,
            tcp_keepalive_secs: "20".to_owned(),
            tcp_keepalive_interval: "8".to_owned(),
            tcp_proxy: String::new(),
            tls_hostname: String::new(),
            tls_trusted_root: String::new(),
            tls_pkcs12: String::new(),
            tls_pkcs12_password: String::new(),
            noise_pattern: "Noise_NK_25519_ChaChaPoly_BLAKE2s".to_owned(),
            noise_local_private_key: String::new(),
            noise_remote_public_key: String::new(),
            websocket_tls: false,
        }
    }
}

impl From<&TransportConfig> for TransportForm {
    fn from(t: &TransportConfig) -> TransportForm {
        let mut form = TransportForm {
            transport_type: t.transport_type,
            tcp_nodelay: t.tcp.nodelay,
            tcp_keepalive_secs: t.tcp.keepalive_secs.to_string(),
            tcp_keepalive_interval: t.tcp.keepalive_interval.to_string(),
            tcp_proxy: t
                .tcp
                .proxy
                .as_ref()
                .map(|u| u.to_string())
                .unwrap_or_default(),
            ..Default::default()
        };

        if let Some(tls) = &t.tls {
            form.tls_hostname = tls.hostname.clone().unwrap_or_default();
            form.tls_trusted_root = tls.trusted_root.clone().unwrap_or_default();
            form.tls_pkcs12 = tls.pkcs12.clone().unwrap_or_default();
            form.tls_pkcs12_password = tls
                .pkcs12_password
                .as_ref()
                .map(|p| p.expose().to_owned())
                .unwrap_or_default();
        }

        if let Some(noise) = &t.noise {
            form.noise_pattern = noise.pattern.clone();
            form.noise_local_private_key = noise
                .local_private_key
                .as_ref()
                .map(|k| k.expose().to_owned())
                .unwrap_or_default();
            form.noise_remote_public_key = noise.remote_public_key.clone().unwrap_or_default();
        }

        if let Some(ws) = &t.websocket {
            form.websocket_tls = ws.tls;
        }

        form
    }
}

impl TransportForm {
    fn to_config(&self) -> Result<TransportConfig> {
        let tls = if self.transport_type == TransportType::Tls
            || (self.transport_type == TransportType::Websocket && self.websocket_tls)
        {
            Some(TlsConfig {
                hostname: non_empty(&self.tls_hostname),
                trusted_root: non_empty(&self.tls_trusted_root),
                pkcs12: non_empty(&self.tls_pkcs12),
                pkcs12_password: non_empty(&self.tls_pkcs12_password).map(MaskedString::from),
            })
        } else {
            None
        };

        let noise = if self.transport_type == TransportType::Noise {
            Some(NoiseConfig {
                pattern: if self.noise_pattern.trim().is_empty() {
                    "Noise_NK_25519_ChaChaPoly_BLAKE2s".to_owned()
                } else {
                    self.noise_pattern.trim().to_owned()
                },
                local_private_key: non_empty(&self.noise_local_private_key).map(MaskedString::from),
                remote_public_key: non_empty(&self.noise_remote_public_key),
            })
        } else {
            None
        };

        let websocket = if self.transport_type == TransportType::Websocket {
            Some(WebsocketConfig {
                tls: self.websocket_tls,
            })
        } else {
            None
        };

        Ok(TransportConfig {
            transport_type: self.transport_type,
            tcp: TcpConfig {
                nodelay: self.tcp_nodelay,
                keepalive_secs: parse_u64(&self.tcp_keepalive_secs, "keepalive_secs")?,
                keepalive_interval: parse_u64(&self.tcp_keepalive_interval, "keepalive_interval")?,
                proxy: match non_empty(&self.tcp_proxy) {
                    Some(p) => Some(p.parse().with_context(|| "Invalid proxy URL")?),
                    None => None,
                },
            },
            tls,
            noise,
            websocket,
        })
    }
}

struct ServiceForm {
    name: String,
    service_type: ServiceType,
    local_addr: String,
    prefer_ipv6: bool,
    token: String,
    nodelay: Option<bool>,
    retry_interval: String,
}

impl Default for ServiceForm {
    fn default() -> ServiceForm {
        ServiceForm {
            name: String::new(),
            service_type: ServiceType::Tcp,
            local_addr: String::new(),
            prefer_ipv6: false,
            token: String::new(),
            nodelay: None,
            retry_interval: String::new(),
        }
    }
}

impl From<&ClientServiceConfig> for ServiceForm {
    fn from(c: &ClientServiceConfig) -> ServiceForm {
        ServiceForm {
            name: c.name.clone(),
            service_type: c.service_type,
            local_addr: c.local_addr.clone(),
            prefer_ipv6: c.prefer_ipv6,
            token: c
                .token
                .as_ref()
                .map(|t| t.expose().to_owned())
                .unwrap_or_default(),
            nodelay: c.nodelay,
            retry_interval: c.retry_interval.map(|v| v.to_string()).unwrap_or_default(),
        }
    }
}

impl ServiceForm {
    fn to_config(&self) -> Result<ClientServiceConfig> {
        Ok(ClientServiceConfig {
            service_type: self.service_type,
            name: self.name.trim().to_owned(),
            local_addr: self.local_addr.trim().to_owned(),
            prefer_ipv6: self.prefer_ipv6,
            token: non_empty(&self.token).map(MaskedString::from),
            nodelay: self.nodelay,
            retry_interval: parse_optional_u64(&self.retry_interval, "retry_interval")?,
        })
    }
}

fn non_empty(s: &str) -> Option<String> {
    let s = s.trim();
    if s.is_empty() {
        None
    } else {
        Some(s.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: &str = r#"
[client]
remote_addr = "example.com:2333"
default_token = "token"
heartbeat_timeout = 40
retry_interval = 2

[client.transport]
type = "tcp"

[client.transport.tcp]
proxy = "socks5://user:passwd@127.0.0.1:1080"

[client.services.foo]
local_addr = "127.0.0.1:22"

[client.services.bar]
type = "udp"
local_addr = "127.0.0.1:53"
token = "another"
"#;

    #[test]
    fn test_form_roundtrip() {
        let mut config = crate::config::Config::parse_str(CONFIG).unwrap();
        config.validate().unwrap();

        let client = config.client.as_ref().unwrap();
        let form = ConfigForm::from(client);
        let converted = form.to_client_config().unwrap();

        assert_eq!(*client, converted);
    }

    #[test]
    fn test_default_form_is_valid() {
        let form = ConfigForm::default();
        let config = Config {
            server: None,
            client: Some(form.to_client_config().unwrap()),
        };

        let serialized = toml::to_string_pretty(&config).unwrap();
        crate::config::Config::validate_str(&serialized).unwrap();
    }

    #[test]
    fn test_render_all_tabs() {
        let (_log_tx, log_rx) = mpsc::unbounded_channel();
        let mut app = GuiApp::new_inner(PathBuf::from("does_not_exist.toml"), log_rx);
        app.form.services.push(ServiceForm {
            name: "foo".to_owned(),
            local_addr: "127.0.0.1:22".to_owned(),
            ..Default::default()
        });

        let ctx = egui::Context::default();

        for tab in [Tab::Client, Tab::Services, Tab::Transport, Tab::Logs] {
            app.tab = tab;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1024.0, 780.0),
                )),
                ..Default::default()
            };

            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| match app.tab {
                    Tab::Client => app.client_tab(ui),
                    Tab::Services => app.services_tab(ui),
                    Tab::Transport => app.transport_tab(ui),
                    Tab::Logs => app.logs_tab(ui),
                });
            });
        }
    }

    #[test]
    fn test_empty_service_name() {
        let mut form = ConfigForm::default();
        form.services.push(ServiceForm::default());
        assert!(form.to_client_config().is_err());
    }
}
