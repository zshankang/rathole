//! The web management UI of the server
//!
//! It serves a small single page application and a JSON API that exposes the
//! runtime status of the services and allows editing the configuration file.
//! All the modifications are done by rewriting the configuration file, so the
//! existing hot-reload machinery takes care of applying them.

use crate::config::{
    Config, ServerConfig, ServerServiceConfig, ServiceType, TransportType, WebConfig,
};
use crate::protocol::Digest;
use crate::stats::{ServiceStatsMap, ServiceStatsSnapshot};
use axum::{
    extract::{Path as AxumPath, State},
    http::{header, Request, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post, put},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use tokio::fs;
use tokio::sync::{broadcast, RwLock};
use tracing::{error, info};

const INDEX_HTML: &str = include_str!("assets/index.html");
const APP_JS: &str = include_str!("assets/app.js");
const STYLE_CSS: &str = include_str!("assets/style.css");

/// The shared state of the web management UI
pub struct WebState {
    // The `[server]` config block
    config: Arc<ServerConfig>,
    // The same map as the one held by the server
    services: Arc<RwLock<HashMap<Digest, ServerServiceConfig>>>,
    stats: ServiceStatsMap,
    config_path: PathBuf,
    started: Instant,
}

impl WebState {
    pub fn new(
        config: Arc<ServerConfig>,
        services: Arc<RwLock<HashMap<Digest, ServerServiceConfig>>>,
        stats: ServiceStatsMap,
        config_path: PathBuf,
    ) -> WebState {
        WebState {
            config,
            services,
            stats,
            config_path,
            started: Instant::now(),
        }
    }
}

/// Spawn the web management UI. It shuts down gracefully when `shutdown_rx`
/// receives a message or the sender is dropped.
pub fn spawn(
    config: WebConfig,
    state: WebState,
    mut shutdown_rx: broadcast::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let bind_addr = config.bind_addr.clone();
        let addr = match crate::helper::to_socket_addr(&bind_addr).await {
            Ok(a) => a,
            Err(e) => {
                error!(
                    "Failed to resolve the address of the web management UI `{}`: {:#}",
                    bind_addr, e
                );
                return;
            }
        };

        let app = router(Arc::new(state), &config);
        let server = axum::Server::bind(&addr)
            .serve(app.into_make_service())
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.recv().await;
            });

        info!("Web management UI listening at http://{}", bind_addr);

        if let Err(e) = server.await {
            error!("The web management UI exited with an error: {:#}", e);
        }
    })
}

struct Auth {
    expected: String,
}

fn router(state: Arc<WebState>, config: &WebConfig) -> Router {
    let auth = Arc::new(Auth {
        expected: format!(
            "Basic {}",
            base64::encode(format!("{}:{}", config.username, &*config.password))
        ),
    });

    Router::new()
        .route("/", get(index))
        .route("/assets/app.js", get(app_js))
        .route("/assets/style.css", get(style_css))
        .route("/api/overview", get(overview))
        .route("/api/services", get(list_services).post(add_service))
        .route(
            "/api/services/:name",
            put(update_service).delete(delete_service),
        )
        .route("/api/config", get(get_config).put(put_config))
        .route("/api/config/validate", post(validate_config))
        .layer(middleware::from_fn_with_state(auth, authenticate))
        .with_state(state)
}

async fn authenticate<B>(
    State(auth): State<Arc<Auth>>,
    req: Request<B>,
    next: Next<B>,
) -> Response {
    let authorized = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(|v| v == auth.expected)
        .unwrap_or(false);

    if authorized {
        next.run(req).await
    } else {
        (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Basic realm=\"rathole\"")],
            Json(serde_json::json!({"error": "Unauthorized"})),
        )
            .into_response()
    }
}

async fn index() -> Html<&'static str> {
    Html(INDEX_HTML)
}

async fn app_js() -> impl IntoResponse {
    (
        [(
            header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )],
        APP_JS,
    )
}

async fn style_css() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        STYLE_CSS,
    )
}

#[derive(Serialize)]
struct Overview {
    version: &'static str,
    uptime_secs: u64,
    bind_addr: String,
    transport: TransportType,
    heartbeat_interval: u64,
    config_path: String,
    hot_reload: bool,
    services: usize,
    connected: usize,
    connections: u64,
    total_connections: u64,
    bytes_in: u64,
    bytes_out: u64,
}

async fn overview(State(state): State<Arc<WebState>>) -> Json<Overview> {
    let services = state.services.read().await;
    let stats = state.stats.snapshot().await;

    let mut overview = Overview {
        version: env!("CARGO_PKG_VERSION"),
        uptime_secs: state.started.elapsed().as_secs(),
        bind_addr: state.config.bind_addr.clone(),
        transport: state.config.transport.transport_type,
        heartbeat_interval: state.config.heartbeat_interval,
        config_path: state.config_path.display().to_string(),
        hot_reload: cfg!(feature = "hot-reload"),
        services: services.len(),
        connected: 0,
        connections: 0,
        total_connections: 0,
        bytes_in: 0,
        bytes_out: 0,
    };

    for s in services.values() {
        if let Some(snapshot) = stats.get(&s.name) {
            if snapshot.connected {
                overview.connected += 1;
            }
            overview.connections += snapshot.connections;
            overview.total_connections += snapshot.total_connections;
            overview.bytes_in += snapshot.bytes_in;
            overview.bytes_out += snapshot.bytes_out;
        }
    }

    Json(overview)
}

#[derive(Serialize)]
struct ServiceView {
    name: String,
    #[serde(rename = "type")]
    service_type: ServiceType,
    bind_addr: String,
    nodelay: Option<bool>,
    has_token: bool,
    #[serde(flatten)]
    stats: ServiceStatsSnapshot,
}

async fn list_services(State(state): State<Arc<WebState>>) -> Json<Vec<ServiceView>> {
    let services = state.services.read().await;
    let stats = state.stats.snapshot().await;

    let mut ret: Vec<ServiceView> = services
        .values()
        .map(|s| ServiceView {
            name: s.name.clone(),
            service_type: s.service_type,
            bind_addr: s.bind_addr.clone(),
            nodelay: s.nodelay,
            has_token: s.token.is_some(),
            stats: stats.get(&s.name).cloned().unwrap_or_default(),
        })
        .collect();

    ret.sort_by(|a, b| a.name.cmp(&b.name));
    Json(ret)
}

#[derive(Deserialize)]
struct NewService {
    name: String,
    #[serde(rename = "type", default)]
    service_type: ServiceType,
    bind_addr: String,
    #[serde(default)]
    token: Option<String>,
    #[serde(default)]
    nodelay: Option<bool>,
}

#[derive(Deserialize)]
struct ServiceUpdate {
    #[serde(rename = "type", default)]
    service_type: ServiceType,
    bind_addr: String,
    #[serde(default)]
    token: Option<String>,
    /// Keep the token of the existing service. Used when the token field is left blank
    #[serde(default)]
    keep_token: bool,
    #[serde(default)]
    nodelay: Option<bool>,
}

fn valid_service_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

async fn add_service(
    State(state): State<Arc<WebState>>,
    Json(req): Json<NewService>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if !valid_service_name(&req.name) {
        return Err(ApiError::bad_request(
            "The service name can only contain letters, digits, `-` and `_`",
        ));
    }
    if req.bind_addr.is_empty() {
        return Err(ApiError::bad_request("The `bind_addr` is required"));
    }

    let name = req.name.clone();
    mutate_config(&state, |config| {
        let server = config
            .server
            .as_mut()
            .ok_or_else(|| "The `[server]` block is missing".to_string())?;

        if server.services.contains_key(&name) {
            return Err(format!("The service `{}` already exists", name));
        }

        server.services.insert(
            name.clone(),
            ServerServiceConfig {
                service_type: req.service_type,
                name: name.clone(),
                bind_addr: req.bind_addr.clone(),
                token: req.token.as_deref().map(Into::into),
                nodelay: req.nodelay,
            },
        );

        Ok(())
    })
    .await?;

    Ok(Json(serde_json::json!({"ok": true})))
}

async fn update_service(
    AxumPath(name): AxumPath<String>,
    State(state): State<Arc<WebState>>,
    Json(req): Json<ServiceUpdate>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if req.bind_addr.is_empty() {
        return Err(ApiError::bad_request("The `bind_addr` is required"));
    }

    mutate_config(&state, |config| {
        let server = config
            .server
            .as_mut()
            .ok_or_else(|| "The `[server]` block is missing".to_string())?;

        let service = server
            .services
            .get_mut(&name)
            .ok_or_else(|| format!("The service `{}` doesn't exist", name))?;

        service.service_type = req.service_type;
        service.bind_addr = req.bind_addr.clone();
        service.nodelay = req.nodelay;
        if !req.keep_token {
            service.token = req.token.as_deref().map(Into::into);
        }

        Ok(())
    })
    .await?;

    Ok(Json(serde_json::json!({"ok": true})))
}

async fn delete_service(
    AxumPath(name): AxumPath<String>,
    State(state): State<Arc<WebState>>,
) -> Result<Json<serde_json::Value>, ApiError> {
    mutate_config(&state, |config| {
        let server = config
            .server
            .as_mut()
            .ok_or_else(|| "The `[server]` block is missing".to_string())?;

        if server.services.remove(&name).is_none() {
            return Err(format!("The service `{}` doesn't exist", name));
        }

        Ok(())
    })
    .await?;

    Ok(Json(serde_json::json!({"ok": true})))
}

async fn get_config(State(state): State<Arc<WebState>>) -> Result<Response, ApiError> {
    let content = read_config(&state.config_path).await?;
    Ok((
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        content,
    )
        .into_response())
}

async fn put_config(
    State(state): State<Arc<WebState>>,
    body: String,
) -> Result<Json<serde_json::Value>, ApiError> {
    Config::validate_str(&body).map_err(|e| ApiError::bad_request(format!("{:#}", e)))?;
    write_config(&state.config_path, &body).await?;

    Ok(Json(serde_json::json!({
        "ok": true,
        "hot_reload": cfg!(feature = "hot-reload"),
    })))
}

async fn validate_config(body: String) -> Result<Json<serde_json::Value>, ApiError> {
    Config::validate_str(&body).map_err(|e| ApiError::bad_request(format!("{:#}", e)))?;
    Ok(Json(serde_json::json!({"ok": true})))
}

/// Read the configuration file, apply `f` to it and write it back if it's still valid
async fn mutate_config<F>(state: &WebState, f: F) -> Result<(), ApiError>
where
    F: FnOnce(&mut Config) -> std::result::Result<(), String>,
{
    let content = read_config(&state.config_path).await?;
    let mut config = Config::parse_str(&content)
        .map_err(|e| ApiError::internal(format!("Failed to parse the config: {:#}", e)))?;

    f(&mut config).map_err(ApiError::bad_request)?;

    let new_content = toml::to_string_pretty(&config)
        .map_err(|e| ApiError::internal(format!("Failed to serialize the config: {:#}", e)))?;

    Config::validate_str(&new_content).map_err(|e| {
        ApiError::bad_request(format!("The changed configuration is invalid: {:#}", e))
    })?;

    write_config(&state.config_path, &new_content).await
}

async fn read_config(path: &Path) -> Result<String, ApiError> {
    fs::read_to_string(path).await.map_err(|e| {
        ApiError::internal(format!(
            "Failed to read the config {}: {}",
            path.display(),
            e
        ))
    })
}

/// Write the config to a temporary file first, so that the config watcher never
/// sees a partially written file
async fn write_config(path: &Path, content: &str) -> Result<(), ApiError> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);

    let failed = |e: std::io::Error| {
        ApiError::internal(format!(
            "Failed to write the config {}: {}",
            path.display(),
            e
        ))
    };

    fs::write(&tmp, content).await.map_err(failed)?;
    match fs::rename(&tmp, path).await {
        Ok(()) => Ok(()),
        Err(_) => {
            // Fallback for the file systems that don't support renaming over a file
            fs::write(path, content).await.map_err(failed)?;
            let _ = fs::remove_file(&tmp).await;
            Ok(())
        }
    }
}

struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn bad_request(message: impl Into<String>) -> ApiError {
        ApiError {
            status: StatusCode::BAD_REQUEST,
            message: message.into(),
        }
    }

    fn internal(message: impl Into<String>) -> ApiError {
        ApiError {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: message.into(),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(serde_json::json!({"error": self.message})),
        )
            .into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_valid_service_name() {
        assert!(valid_service_name("my_nas_ssh"));
        assert!(valid_service_name("service-1"));
        assert!(!valid_service_name(""));
        assert!(!valid_service_name("a.b"));
        assert!(!valid_service_name("a b"));
    }

    #[test]
    fn test_auth_header() {
        let auth = Auth {
            expected: format!("Basic {}", base64::encode("user:password")),
        };
        assert_eq!(auth.expected, "Basic dXNlcjpwYXNzd29yZA==");
    }
}
