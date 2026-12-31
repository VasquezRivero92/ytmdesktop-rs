pub mod api_v1;

use api_v1::{build_router, CompanionSharedState, MAX_PENDING_AUTH_PROMPTS, MAX_WS_CONNECTIONS};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::sync::{mpsc, RwLock, Semaphore};
use tokio::task::JoinHandle;
use tracing::{info, warn};
use ytmd_core::{
    AppConfig, ConfigPersistence, PendingAuthRequest, PlayerCommandSender, PlayerStateStore,
};

pub struct CompanionServerHandle {
    task: JoinHandle<()>,
    mdns_daemon: Option<mdns_sd::ServiceDaemon>,
}

impl CompanionServerHandle {
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        port: u16,
        allow_lan: bool,
        cors_wildcard: bool,
        store: PlayerStateStore,
        cmd_tx: PlayerCommandSender,
        auth_prompt_tx: mpsc::Sender<PendingAuthRequest>,
        config: Arc<RwLock<AppConfig>>,
        persistence: Option<Arc<dyn ConfigPersistence>>,
    ) -> Self {
        let shared = CompanionSharedState {
            store,
            cmd_tx,
            auth_prompt_tx,
            config,
            persistence,
            temp_codes: Arc::new(RwLock::new(HashMap::new())),
            auth_prompt_permits: Arc::new(Semaphore::new(MAX_PENDING_AUTH_PROMPTS)),
            ws_permits: Arc::new(Semaphore::new(MAX_WS_CONNECTIONS)),
        };

        let router = build_router(shared, cors_wildcard);
        let bind_ip = if allow_lan {
            [0, 0, 0, 0]
        } else {
            [127, 0, 0, 1]
        };
        let addr = SocketAddr::from((bind_ip, port));

        let task = tokio::spawn(async move {
            match tokio::net::TcpListener::bind(addr).await {
                Ok(listener) => {
                    info!("Companion server listening on http://{addr}");
                    if let Err(e) = axum::serve(listener, router).await {
                        warn!("Companion server exited: {e}");
                    }
                }
                Err(e) => {
                    warn!("Failed to bind Companion server on {addr}: {e}");
                }
            }
        });

        let mdns_daemon = if allow_lan { start_mdns(port) } else { None };

        Self { task, mdns_daemon }
    }

    pub fn stop(self) {
        self.task.abort();
        if let Some(daemon) = self.mdns_daemon {
            let _ = daemon.shutdown();
        }
    }
}

fn start_mdns(port: u16) -> Option<mdns_sd::ServiceDaemon> {
    let daemon = mdns_sd::ServiceDaemon::new().ok()?;
    let service_type = "_ytmdesktop._tcp.local.";
    let instance_name = "ytmdesktop-rs";
    let host_name = "ytmdesktop-rs.local.";
    if let Ok(info) =
        mdns_sd::ServiceInfo::new(service_type, instance_name, host_name, "", port, None)
    {
        if let Err(e) = daemon.register(info) {
            warn!("mDNS registration failed: {e}");
        }
    }
    Some(daemon)
}
