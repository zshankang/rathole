//! Install rathole as a system service
//!
//! - Linux: a systemd unit
//! - macOS: a launchd daemon
//! - Windows: a Windows service

use crate::cli::Cli;
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use tracing::info;

pub const DEFAULT_SERVICE_NAME: &str = "rathole";

fn validate_name(name: &str) -> Result<()> {
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        bail!("The service name can only contain letters, digits, `-` and `_`");
    }
    Ok(())
}

/// The absolute path of the config file
fn absolute_config_path(args: &Cli) -> Result<PathBuf> {
    let path = args
        .config_path
        .as_ref()
        .context("The path to the configuration file is required")?;

    std::fs::canonicalize(path)
        .with_context(|| format!("Failed to resolve the path {}", path.display()))
}

/// The arguments of the command line that the service should run with
fn service_arguments(args: &Cli) -> Vec<String> {
    let mut ret = Vec::new();
    if args.server {
        ret.push("--server".to_owned());
    } else if args.client {
        ret.push("--client".to_owned());
    }
    ret
}

fn install_with(args: &Cli, name: &str, gui: bool) -> Result<()> {
    validate_name(name)?;

    let config = absolute_config_path(args)?;
    let exe = std::env::current_exe().with_context(|| "Failed to locate the executable")?;

    let mut extra = service_arguments(args);
    // The GUI binary has to be told not to open a window when it runs as a service
    if gui && cfg!(not(windows)) {
        extra.insert(0, "--headless".to_owned());
    }

    platform::install(&exe, &config, &extra, name)?;

    info!(
        "The service `{}` is installed and will start on boot. Configuration: {}",
        name,
        config.display()
    );

    Ok(())
}

/// Install the command line binary as a system service
pub fn install(args: &Cli, name: &str) -> Result<()> {
    install_with(args, name, false)
}

/// Install the GUI binary as a system service. It runs headless, without a window
pub fn install_gui(config_path: &Path, name: &str) -> Result<()> {
    let args = Cli {
        config_path: Some(config_path.to_path_buf()),
        client: true,
        ..Default::default()
    };

    install_with(&args, name, true)
}

pub fn uninstall(name: &str) -> Result<()> {
    validate_name(name)?;
    platform::uninstall(name)?;
    info!("The service `{}` is uninstalled", name);
    Ok(())
}

/// Whether the service is installed. Any error means "not installed"
pub fn is_installed(name: &str) -> bool {
    validate_name(name).is_ok() && platform::is_installed(name)
}

#[cfg(unix)]
fn shell(command: &str, args: &[&str]) -> Result<()> {
    use std::process::Command;

    let output = Command::new(command)
        .args(args)
        .output()
        .with_context(|| format!("Failed to run `{} {}`", command, args.join(" ")))?;

    if !output.status.success() {
        bail!(
            "`{} {}` failed: {}{}",
            command,
            args.join(" "),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    Ok(())
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;

    const UNIT_DIR: &str = "/etc/systemd/system";

    fn unit_path(name: &str) -> PathBuf {
        Path::new(UNIT_DIR).join(format!("{}.service", name))
    }

    pub fn install(exe: &Path, config: &Path, extra: &[String], name: &str) -> Result<()> {
        let mut exec_start = format!("{}", exe.display());
        for arg in extra {
            exec_start.push(' ');
            exec_start.push_str(arg);
        }
        exec_start.push(' ');
        exec_start.push_str(&config.display().to_string());

        let unit = format!(
            "[Unit]
Description=rathole reverse proxy
Documentation=https://github.com/rapiz1/rathole
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
ExecStart={}
Restart=always
RestartSec=3
LimitNOFILE=1048576

[Install]
WantedBy=multi-user.target
",
            exec_start
        );

        std::fs::write(unit_path(name), unit)
            .with_context(|| "Failed to write the systemd unit. Are you running as root?")?;

        shell("systemctl", &["daemon-reload"])?;
        shell("systemctl", &["enable", "--now", name])
            .with_context(|| format!("Failed to enable the service `{}`", name))?;

        Ok(())
    }

    pub fn uninstall(name: &str) -> Result<()> {
        let _ = shell("systemctl", &["stop", name]);
        let _ = shell("systemctl", &["disable", name]);

        match std::fs::remove_file(unit_path(name)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(e)
                    .with_context(|| "Failed to remove the systemd unit. Are you running as root?")
            }
        }

        shell("systemctl", &["daemon-reload"])?;
        Ok(())
    }

    pub fn is_installed(name: &str) -> bool {
        unit_path(name).exists()
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;

    const DAEMON_DIR: &str = "/Library/LaunchDaemons";

    fn plist_path(name: &str) -> PathBuf {
        Path::new(DAEMON_DIR).join(format!("io.rathole.{}.plist", name))
    }

    pub fn install(exe: &Path, config: &Path, extra: &[String], name: &str) -> Result<()> {
        let mut arguments = format!("        <string>{}</string>\n", exe.display());
        for arg in extra {
            arguments.push_str(&format!("        <string>{}</string>\n", arg));
        }
        arguments.push_str(&format!(
            "        <string>{}</string>\n",
            config.display()
        ));

        let plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>io.rathole.{name}</string>
    <key>ProgramArguments</key>
    <array>
{arguments}    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <true/>
    <key>StandardOutPath</key>
    <string>/var/log/rathole.{name}.log</string>
    <key>StandardErrorPath</key>
    <string>/var/log/rathole.{name}.err.log</string>
</dict>
</plist>
"#,
            name = name,
            arguments = arguments
        );

        let path = plist_path(name);
        std::fs::write(&path, plist)
            .with_context(|| "Failed to write the launchd plist. Are you running as root?")?;

        shell("launchctl", &["load", "-w", &path.display().to_string()])
            .with_context(|| format!("Failed to load the service `{}`", name))?;

        Ok(())
    }

    pub fn uninstall(name: &str) -> Result<()> {
        let path = plist_path(name);
        let _ = shell("launchctl", &["unload", "-w", &path.display().to_string()]);

        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(e)
                    .with_context(|| "Failed to remove the launchd plist. Are you running as root?")
            }
        }

        Ok(())
    }

    pub fn is_installed(name: &str) -> bool {
        plist_path(name).exists()
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::ffi::OsString;
    use windows_service::service::{
        ServiceAccess, ServiceErrorControl, ServiceInfo, ServiceStartType, ServiceType,
    };
    use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};

    fn open_manager(access: ServiceManagerAccess) -> Result<ServiceManager> {
        ServiceManager::local_computer(None::<&str>, access).with_context(|| {
            "Failed to open the service manager. Are you running as an administrator?"
        })
    }

    pub fn install(exe: &Path, config: &Path, extra: &[String], name: &str) -> Result<()> {
        let manager =
            open_manager(ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE)?;

        let mut launch_arguments = vec![
            OsString::from("--service-run"),
            OsString::from("--service-name"),
            OsString::from(name),
        ];
        launch_arguments.extend(extra.iter().map(OsString::from));
        launch_arguments.push(config.as_os_str().to_owned());

        let service_info = ServiceInfo {
            name: OsString::from(name),
            display_name: OsString::from(format!("rathole ({})", name)),
            service_type: ServiceType::OWN_PROCESS,
            start_type: ServiceStartType::AutoStart,
            error_control: ServiceErrorControl::Normal,
            executable_path: exe.to_path_buf(),
            launch_arguments,
            dependencies: vec![],
            account_name: None,
            account_password: None,
        };

        let service = manager
            .create_service(
                &service_info,
                ServiceAccess::CHANGE_CONFIG | ServiceAccess::START,
            )
            .with_context(|| format!("Failed to create the service `{}`", name))?;

        let _ = service.set_description("A reverse proxy for NAT traversal");

        let _ = service.start::<std::ffi::OsString>(&[]);

        Ok(())
    }

    pub fn uninstall(name: &str) -> Result<()> {
        let manager = open_manager(ServiceManagerAccess::CONNECT)?;

        let service = manager
            .open_service(
                name,
                ServiceAccess::STOP | ServiceAccess::DELETE | ServiceAccess::QUERY_STATUS,
            )
            .with_context(|| format!("Failed to open the service `{}`", name))?;

        let _ = service.stop();
        service
            .delete()
            .with_context(|| format!("Failed to delete the service `{}`", name))?;

        Ok(())
    }

    pub fn is_installed(name: &str) -> bool {
        match ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT) {
            Ok(manager) => manager
                .open_service(name, ServiceAccess::QUERY_STATUS)
                .is_ok(),
            Err(_) => false,
        }
    }
}

#[cfg(windows)]
mod windows_service_impl {
    use super::*;
    use std::ffi::OsString;
    use std::io::Write;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use windows_service::service::{
        ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus,
        ServiceType,
    };
    use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
    use windows_service::{define_windows_service, service_dispatcher};

    define_windows_service!(ffi_service_main, service_main);

    /// Run as a Windows service. The dispatcher must be started from the main thread
    pub fn run(args: Cli) -> Result<()> {
        service_dispatcher::start(args.service_name, ffi_service_main)
            .with_context(|| "Failed to start the service dispatcher")?;
        Ok(())
    }

    fn service_main(_arguments: Vec<OsString>) {
        if let Err(e) = run_service() {
            // There is no console, so the error can only go to the log
            tracing::error!("The service exited with an error: {:#}", e);
        }
    }

    fn status(state: ServiceState, controls: ServiceControlAccept) -> ServiceStatus {
        ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: state,
            controls_accepted: controls,
            exit_code: ServiceExitCode::Win32(0),
            checkpoint: 0,
            wait_hint: Duration::default(),
            process_id: None,
        }
    }

    /// A service has no console, so the logs are written to
    /// `%ProgramData%/rathole/<name>.log`
    fn init_logging(name: &str) -> Result<()> {
        let dir = std::env::var_os("ProgramData")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("rathole");
        let _ = std::fs::create_dir_all(&dir);

        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join(format!("{}.log", name)))
            .with_context(|| format!("Failed to open the log file in {}", dir.display()))?;

        let filter = tracing_subscriber::EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| tracing_subscriber::EnvFilter::from("info"));

        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_ansi(false)
            .with_writer(FileWriter(Arc::new(Mutex::new(file))))
            .try_init();

        Ok(())
    }

    struct FileWriter(Arc<Mutex<std::fs::File>>);

    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for FileWriter {
        type Writer = FileWriterGuard<'a>;

        fn make_writer(&'a self) -> Self::Writer {
            FileWriterGuard(self.0.lock().unwrap_or_else(|e| e.into_inner()))
        }
    }

    struct FileWriterGuard<'a>(std::sync::MutexGuard<'a, std::fs::File>);

    impl Write for FileWriterGuard<'_> {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.write(buf)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            self.0.flush()
        }
    }

    fn run_service() -> Result<()> {
        let args = <Cli as clap::Parser>::parse();

        init_logging(&args.service_name)?;

        let (shutdown_tx, shutdown_rx) = tokio::sync::broadcast::channel(1);

        let event_handler = move |control| match control {
            ServiceControl::Stop | ServiceControl::Shutdown => {
                let _ = shutdown_tx.send(true);
                ServiceControlHandlerResult::NoError
            }
            ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
            _ => ServiceControlHandlerResult::NotImplemented,
        };

        let status_handle = service_control_handler::register(&args.service_name, event_handler)
            .with_context(|| "Failed to register the service control handler")?;

        status_handle
            .set_service_status(status(
                ServiceState::Running,
                ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
            ))
            .with_context(|| "Failed to report the service status")?;

        let runtime =
            tokio::runtime::Runtime::new().with_context(|| "Failed to start the runtime")?;
        let ret = runtime.block_on(crate::run(args, shutdown_rx));

        status_handle
            .set_service_status(status(ServiceState::Stopped, ServiceControlAccept::empty()))
            .with_context(|| "Failed to report the service status")?;

        ret
    }
}

#[cfg(windows)]
pub use windows_service_impl::run as run_windows_service;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_validate_name() {
        assert!(validate_name("rathole").is_ok());
        assert!(validate_name("rathole-2").is_ok());
        assert!(validate_name("rathole_2").is_ok());
        assert!(validate_name("").is_err());
        assert!(validate_name("rathole/2").is_err());
        assert!(validate_name("rathole 2").is_err());
    }

    #[test]
    fn test_is_installed_unknown() {
        assert!(!is_installed("rathole-not-installed-test"));
        assert!(!is_installed(""));
    }

    #[test]
    fn test_service_arguments() {
        let mut args = Cli::default();
        assert!(service_arguments(&args).is_empty());

        args.server = true;
        assert_eq!(service_arguments(&args), vec!["--server".to_owned()]);

        args.server = false;
        args.client = true;
        assert_eq!(service_arguments(&args), vec!["--client".to_owned()]);
    }
}
