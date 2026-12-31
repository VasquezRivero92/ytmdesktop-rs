use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use ytmd_core::{AppConfig, PlayerEvent, PlayerStateStore};

const SAVE_QUEUE_CAPACITY: usize = 128;

enum SaveRequest {
    Debounced {
        rev: u64,
        snapshot: AppConfig,
    },
    Immediate {
        rev: u64,
        snapshot: AppConfig,
        sync_vault: bool,
        ack: oneshot::Sender<Result<(), String>>,
    },
    Flush {
        final_snapshot: Option<(u64, AppConfig)>,
        ack: oneshot::Sender<Result<(), String>>,
    },
}

/// Single-writer serialized persistence coordinator for `AppConfig` and OS vault secrets.
/// Guarantees monotonic revision ordering, debounced coalescing, and synchronous shutdown flush.
#[derive(Clone)]
pub struct ConfigSaver {
    tx: mpsc::Sender<SaveRequest>,
    seq: Arc<AtomicU64>,
}

impl ConfigSaver {
    pub fn spawn_default(store: PlayerStateStore) -> Self {
        Self::spawn_internal(
            AppConfig::default_config_path(),
            Duration::from_millis(300),
            store,
            true,
        )
    }

    #[cfg(test)]
    pub fn spawn_to_path(path: PathBuf, debounce: Duration, store: PlayerStateStore) -> Self {
        Self::spawn_internal(path, debounce, store, false)
    }

    fn spawn_internal(
        path: PathBuf,
        debounce: Duration,
        store: PlayerStateStore,
        sync_vault_enabled: bool,
    ) -> Self {
        let (tx, mut rx) = mpsc::channel::<SaveRequest>(SAVE_QUEUE_CAPACITY);
        let seq = Arc::new(AtomicU64::new(0));
        tokio::spawn(async move {
            let mut last_persisted_rev: u64 = 0;
            let mut pending: Option<(u64, AppConfig)> = None;
            let debounce_sleep = tokio::time::sleep(Duration::from_secs(86400));
            tokio::pin!(debounce_sleep);
            let mut debounce_active = false;

            loop {
                tokio::select! {
                    biased;
                    maybe_req = rx.recv() => {
                        let Some(req) = maybe_req else {
                            if let Some((rev, snap)) = pending.take() {
                                if rev > last_persisted_rev {
                                    let _ = persist_snapshot(&path, snap, false, sync_vault_enabled).await;
                                }
                            }
                            break;
                        };
                        match req {
                            SaveRequest::Debounced { rev, snapshot } => {
                                if rev > last_persisted_rev
                                    && pending.as_ref().is_none_or(|(p_rev, _)| rev > *p_rev)
                                {
                                    pending = Some((rev, snapshot));
                                    if !debounce.is_zero() {
                                        debounce_sleep.as_mut().reset(tokio::time::Instant::now() + debounce);
                                        debounce_active = true;
                                    } else if let Some((r, snap)) = pending.take() {
                                        match persist_snapshot(&path, snap, false, sync_vault_enabled).await {
                                            Ok(()) => last_persisted_rev = r,
                                            Err(e) => {
                                                tracing::warn!(error = %e, "Failed to persist config asynchronously");
                                                store.emit(PlayerEvent::Error(format!("Error al guardar: {e}")));
                                            }
                                        }
                                    }
                                }
                            }
                            SaveRequest::Immediate { rev, snapshot, sync_vault, ack } => {
                                debounce_active = false;
                                if rev <= last_persisted_rev {
                                    let _ = ack.send(Ok(()));
                                    continue;
                                }
                                // Discard any older pending debounced snapshot superseded by this immediate save.
                                if pending.as_ref().is_some_and(|(p_rev, _)| *p_rev <= rev) {
                                    pending = None;
                                }
                                let res = persist_snapshot(&path, snapshot, sync_vault, sync_vault_enabled).await;
                                if res.is_ok() {
                                    last_persisted_rev = rev;
                                }
                                let _ = ack.send(res);
                            }
                            SaveRequest::Flush { final_snapshot, ack } => {
                                debounce_active = false;
                                if let Some((rev, snap)) = final_snapshot {
                                    if rev > last_persisted_rev
                                        && pending.as_ref().is_none_or(|(p_rev, _)| rev > *p_rev)
                                    {
                                        pending = Some((rev, snap));
                                    }
                                }
                                let res = if let Some((rev, snap)) = pending.take() {
                                    if rev > last_persisted_rev {
                                        let r = persist_snapshot(&path, snap, false, sync_vault_enabled).await;
                                        if r.is_ok() {
                                            last_persisted_rev = rev;
                                        }
                                        r
                                    } else {
                                        Ok(())
                                    }
                                } else {
                                    Ok(())
                                };
                                let _ = ack.send(res);
                            }
                        }
                    }
                    _ = &mut debounce_sleep, if debounce_active => {
                        debounce_active = false;
                        if let Some((rev, snap)) = pending.take() {
                            if rev > last_persisted_rev {
                                match persist_snapshot(&path, snap, false, sync_vault_enabled).await {
                                    Ok(()) => last_persisted_rev = rev,
                                    Err(e) => {
                                        tracing::warn!(error = %e, "Failed to persist config asynchronously");
                                        store.emit(PlayerEvent::Error(format!("Error al guardar: {e}")));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        });
        Self { tx, seq }
    }

    pub fn schedule_save(&self, snapshot: AppConfig) -> u64 {
        let rev = self.seq.fetch_add(1, Ordering::AcqRel) + 1;
        if let Err(err) = self.tx.try_send(SaveRequest::Debounced { rev, snapshot }) {
            tracing::warn!(error = %err, "ConfigSaver queue full; debounced save dropped");
        }
        rev
    }

    pub async fn save_now(&self, snapshot: AppConfig) -> Result<(), String> {
        self.save_now_internal(snapshot, false).await
    }

    pub async fn save_now_with_vault(&self, snapshot: AppConfig) -> Result<(), String> {
        self.save_now_internal(snapshot, true).await
    }

    async fn save_now_internal(&self, snapshot: AppConfig, sync_vault: bool) -> Result<(), String> {
        let rev = self.seq.fetch_add(1, Ordering::AcqRel) + 1;
        let (ack_tx, ack_rx) = oneshot::channel();
        self.tx
            .send(SaveRequest::Immediate {
                rev,
                snapshot,
                sync_vault,
                ack: ack_tx,
            })
            .await
            .map_err(|_| "ConfigSaver channel closed".to_string())?;
        match tokio::time::timeout(Duration::from_secs(5), ack_rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => Err("ConfigSaver task dropped ack".to_string()),
            Err(_) => Err("ConfigSaver immediate save timed out".to_string()),
        }
    }

    pub async fn flush(
        &self,
        final_snapshot: Option<AppConfig>,
        timeout: Duration,
    ) -> Result<(), String> {
        let final_with_rev = final_snapshot.map(|snap| {
            let rev = self.seq.fetch_add(1, Ordering::AcqRel) + 1;
            (rev, snap)
        });
        let (ack_tx, ack_rx) = oneshot::channel();
        self.tx
            .send(SaveRequest::Flush {
                final_snapshot: final_with_rev,
                ack: ack_tx,
            })
            .await
            .map_err(|_| "ConfigSaver channel closed".to_string())?;
        match tokio::time::timeout(timeout, ack_rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => Err("ConfigSaver task dropped flush ack".to_string()),
            Err(_) => Err("ConfigSaver flush timed out".to_string()),
        }
    }

    pub fn flush_blocking(
        &self,
        rt: &tokio::runtime::Handle,
        final_snapshot: Option<AppConfig>,
        timeout: Duration,
    ) -> Result<(), String> {
        rt.block_on(self.flush(final_snapshot, timeout))
    }
}

async fn persist_snapshot(
    path: &std::path::Path,
    snapshot: AppConfig,
    sync_vault: bool,
    sync_vault_enabled: bool,
) -> Result<(), String> {
    let target = path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        if sync_vault && sync_vault_enabled {
            ytmd_integrations::vault::sync_vault_secrets(&snapshot).map_err(|e| e.to_string())?;
        }
        snapshot.save_to_path(&target).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("ConfigSaver worker panicked: {e}"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn config_saver_coalesces_rapid_saves_and_persists_latest() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let store = PlayerStateStore::new(80, false);
        let saver = ConfigSaver::spawn_to_path(path.clone(), Duration::from_millis(40), store);

        for vol in 10..=109u8 {
            let mut cfg = AppConfig::default();
            cfg.state.volume = vol.min(100);
            saver.schedule_save(cfg);
        }

        tokio::time::sleep(Duration::from_millis(160)).await;
        let loaded = AppConfig::load_from_path(&path).unwrap();
        assert_eq!(loaded.state.volume, 100);
    }

    #[tokio::test]
    async fn config_saver_discards_stale_revision_and_honors_save_now_ack() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let store = PlayerStateStore::new(80, false);
        let saver = ConfigSaver::spawn_to_path(path.clone(), Duration::from_millis(50), store);

        let mut cfg_old = AppConfig::default();
        cfg_old.state.volume = 25;
        let rev_old = saver.schedule_save(cfg_old);

        let mut cfg_new = AppConfig::default();
        cfg_new.state.volume = 77;
        saver.save_now(cfg_new).await.unwrap();
        assert!(rev_old < 2);

        // Wait past debounce window: stale debounced rev_old must NOT overwrite rev 2.
        tokio::time::sleep(Duration::from_millis(120)).await;
        let loaded = AppConfig::load_from_path(&path).unwrap();
        assert_eq!(loaded.state.volume, 77);
    }

    #[tokio::test]
    async fn config_saver_flush_persists_pending_before_shutdown() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let store = PlayerStateStore::new(80, false);
        let saver = ConfigSaver::spawn_to_path(path.clone(), Duration::from_secs(10), store);

        let mut cfg = AppConfig::default();
        cfg.state.volume = 64;
        saver.schedule_save(cfg);

        // Flush immediately without waiting for the 10s debounce.
        saver.flush(None, Duration::from_secs(2)).await.unwrap();
        let loaded = AppConfig::load_from_path(&path).unwrap();
        assert_eq!(loaded.state.volume, 64);
    }

    #[tokio::test]
    async fn config_saver_surfaces_write_error_without_panicking() {
        let dir = tempfile::tempdir().unwrap();
        // Passing a directory path as the file path forces a write error.
        let store = PlayerStateStore::new(80, false);
        let saver =
            ConfigSaver::spawn_to_path(dir.path().to_path_buf(), Duration::from_millis(20), store);

        let res = saver.save_now(AppConfig::default()).await;
        assert!(res.is_err());
    }
}
