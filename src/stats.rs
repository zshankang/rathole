use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::RwLock;

/// Runtime statistics of a service
///
/// All the counters are updated by the forwarding tasks and read by the web
/// management UI, so they are all atomic and never block the data path.
#[derive(Debug, Default)]
pub struct ServiceStats {
    connected: AtomicBool,
    /// Increased on every successful control channel handshake. It's used to
    /// distinguish the current control channel from the stale ones, so that a
    /// stale channel can't mark a service as disconnected.
    epoch: AtomicU64,
    connections: AtomicU64,
    total_connections: AtomicU64,
    bytes_in: AtomicU64,
    bytes_out: AtomicU64,
    last_connected: AtomicU64,
}

/// An immutable snapshot of `ServiceStats` that can be serialized to the web UI
#[derive(Debug, Clone, Default, Serialize)]
pub struct ServiceStatsSnapshot {
    pub connected: bool,
    pub connections: u64,
    pub total_connections: u64,
    pub bytes_in: u64,
    pub bytes_out: u64,
    /// Unix timestamp in seconds of the last successful handshake
    pub last_connected: u64,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl ServiceStats {
    /// Mark the service as connected and return the epoch of this connection
    pub fn set_connected(&self) -> u64 {
        let epoch = self.epoch.fetch_add(1, Ordering::SeqCst) + 1;
        self.last_connected.store(now_secs(), Ordering::Relaxed);
        self.connected.store(true, Ordering::SeqCst);
        epoch
    }

    /// Mark the service as disconnected, only if `epoch` is still the current one
    pub fn set_disconnected(&self, epoch: u64) {
        if self.epoch.load(Ordering::SeqCst) == epoch {
            self.connected.store(false, Ordering::SeqCst);
        }
    }

    pub fn connection_started(&self) {
        self.connections.fetch_add(1, Ordering::Relaxed);
        self.total_connections.fetch_add(1, Ordering::Relaxed);
    }

    pub fn connection_finished(&self) {
        self.connections.fetch_sub(1, Ordering::Relaxed);
    }

    /// `bytes_in` is the traffic from visitors, `bytes_out` is the traffic to visitors
    pub fn add_bytes(&self, bytes_in: u64, bytes_out: u64) {
        self.bytes_in.fetch_add(bytes_in, Ordering::Relaxed);
        self.bytes_out.fetch_add(bytes_out, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> ServiceStatsSnapshot {
        ServiceStatsSnapshot {
            connected: self.connected.load(Ordering::Relaxed),
            connections: self.connections.load(Ordering::Relaxed),
            total_connections: self.total_connections.load(Ordering::Relaxed),
            bytes_in: self.bytes_in.load(Ordering::Relaxed),
            bytes_out: self.bytes_out.load(Ordering::Relaxed),
            last_connected: self.last_connected.load(Ordering::Relaxed),
        }
    }
}

/// Statistics of all the services, indexed by service name
#[derive(Debug, Clone, Default)]
pub struct ServiceStatsMap(Arc<RwLock<HashMap<String, Arc<ServiceStats>>>>);
impl ServiceStatsMap {
    pub fn new() -> ServiceStatsMap {
        Default::default()
    }

    /// Get the statistics of a service, creating it if it doesn't exist yet
    pub async fn get(&self, name: &str) -> Arc<ServiceStats> {
        if let Some(s) = self.0.read().await.get(name) {
            return s.clone();
        }

        let mut wg = self.0.write().await;
        wg.entry(name.to_owned()).or_default().clone()
    }

    pub async fn remove(&self, name: &str) {
        let _ = self.0.write().await.remove(name);
    }

    pub async fn snapshot(&self) -> HashMap<String, ServiceStatsSnapshot> {
        self.0
            .read()
            .await
            .iter()
            .map(|(k, v)| (k.clone(), v.snapshot()))
            .collect()
    }
}

/// A guard that decreases the number of active connections when dropped
pub struct ConnectionGuard(Arc<ServiceStats>);

impl ConnectionGuard {
    pub fn new(stats: Arc<ServiceStats>) -> ConnectionGuard {
        stats.connection_started();
        ConnectionGuard(stats)
    }
}

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.0.connection_finished();
    }
}
