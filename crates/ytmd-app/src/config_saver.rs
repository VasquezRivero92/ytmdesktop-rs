use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, Notify};
use ytmd_core::{AppConfig, ConfigPersistence, PersistFuture, PlayerEvent, PlayerStateStore};

const SAVE_QUEUE_CAPACITY: usize = 128;

type EpochProvider = Arc<dyn Fn() -> u64 + Send + Sync>;

enum SaveRequest {
    Immediate {
        rev: u64,
        snapshot: AppConfig,
        sync_vault: bool,
        expected_auth_epoch: Option<u64>,
        ack: oneshot::Sender<Result<(), String>>,
    },
    Flush {
        final_snapshot: Option<(u64, AppConfig)>,
        ack: oneshot::Sender<Result<(), String>>,
    },
}

/// Single-writer serialized persistence coordinator for `AppConfig` and OS vault secrets.
/// Guarantees monotonic revision ordering, latest-wins debounced coalescing, auth-epoch validation,
/// and synchronous shutdown flush.
#[derive(Clone)]
pub struct ConfigSaver {
    tx: mpsc::Sender<SaveRequest>,
    seq: Arc<AtomicU64>,
    auth_epoch: EpochProvider,
    latest_debounced: Arc<Mutex<Option<(u64, AppConfig)>>>,
    debounce_notify: Arc<Notify>,
}

impl ConfigSaver {
    pub fn spawn_default_with_epoch(
        store: PlayerStateStore,
        auth_epoch_provider: EpochProvider,
    ) -> Self {
        Self::spawn_internal(
            AppConfig::default_config_path(),
            Duration::from_millis(300),
            store,
            true,
            auth_epoch_provider,
        )
    }

    #[cfg(test)]
    pub fn spawn_to_path(path: PathBuf, debounce: Duration, store: PlayerStateStore) -> Self {
        Self::spawn_to_path_with_epoch(path, debounce, store, Arc::new(|| 0))
    }

    #[cfg(test)]
    pub fn spawn_to_path_with_epoch(
        path: PathBuf,
        debounce: Duration,
        store: PlayerStateStore,
        auth_epoch_provider: EpochProvider,
    ) -> Self {
        Self::spawn_internal(path, debounce, store, false, auth_epoch_provider)
    }

    fn spawn_internal(
        path: PathBuf,
        debounce: Duration,
        store: PlayerStateStore,
        sync_vault_enabled: bool,
        auth_epoch_provider: EpochProvider,
    ) -> Self {
        let (tx, mut rx) = mpsc::channel::<SaveRequest>(SAVE_QUEUE_CAPACITY);
        let seq = Arc::new(AtomicU64::new(0));
        let latest_debounced: Arc<Mutex<Option<(u64, AppConfig)>>> = Arc::new(Mutex::new(None));
        let debounce_notify = Arc::new(Notify::new());
        let slot_worker = latest_debounced.clone();
        let notify_worker = debounce_notify.clone();

        let auth_epoch = auth_epoch_provider.clone();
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
                        // Immediate saves leave the slot and its notification together.
                        if !matches!(&maybe_req, Some(SaveRequest::Immediate { .. })) {
                            if let Some((rev, snap)) = take_newer_debounced(&slot_worker, last_persisted_rev, pending.as_ref().map(|(r, _)| *r)) {
                                pending = Some((rev, snap));
                            }
                        }
                        let Some(req) = maybe_req else {
                            if let Some((rev, snap)) = pending.take() {
                                if rev > last_persisted_rev {
                                    let _ = persist_snapshot(&path, snap, false, sync_vault_enabled, None, &auth_epoch_provider).await;
                                }
                            }
                            break;
                        };
                        match req {
                            SaveRequest::Immediate { rev, snapshot, sync_vault, expected_auth_epoch, ack } => {
                                if rev <= last_persisted_rev {
                                    let _ = ack.send(if sync_vault {
                                        Err("Vault save superseded by a newer revision".into())
                                    } else { Ok(()) });
                                    continue;
                                }
                                let res = persist_snapshot(
                                    &path,
                                    snapshot,
                                    sync_vault,
                                    sync_vault_enabled,
                                    expected_auth_epoch,
                                    &auth_epoch_provider,
                                ).await;
                                if res.is_ok() {
                                    last_persisted_rev = rev;
                                    if pending.as_ref().is_some_and(|(r, _)| *r <= rev) {
                                        pending = None;
                                        debounce_active = false;
                                    }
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
                                        let r = persist_snapshot(&path, snap, false, sync_vault_enabled, None, &auth_epoch_provider).await;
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
                    _ = notify_worker.notified() => {
                        if let Some((rev, snap)) = take_newer_debounced(&slot_worker, last_persisted_rev, pending.as_ref().map(|(r, _)| *r)) {
                            pending = Some((rev, snap));
                            if !debounce.is_zero() {
                                debounce_sleep.as_mut().reset(tokio::time::Instant::now() + debounce);
                                debounce_active = true;
                            } else if let Some((r, snap)) = pending.take() {
                                match persist_snapshot(&path, snap, false, sync_vault_enabled, None, &auth_epoch_provider).await {
                                    Ok(()) => last_persisted_rev = r,
                                    Err(e) => {
                                        tracing::warn!(error = %e, "Failed to persist config asynchronously");
                                        store.emit(PlayerEvent::Error(format!("Error al guardar: {e}")));
                                    }
                                }
                            }
                        }
                    }
                    _ = &mut debounce_sleep, if debounce_active => {
                        debounce_active = false;
                        if let Some((rev, snap)) = take_newer_debounced(&slot_worker, last_persisted_rev, pending.as_ref().map(|(r, _)| *r)) {
                            pending = Some((rev, snap));
                        }
                        if let Some((rev, snap)) = pending.take() {
                            if rev > last_persisted_rev {
                                match persist_snapshot(&path, snap, false, sync_vault_enabled, None, &auth_epoch_provider).await {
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
        Self {
            tx,
            seq,
            auth_epoch,
            latest_debounced,
            debounce_notify,
        }
    }

    pub fn schedule_save(&self, snapshot: AppConfig) -> u64 {
        let rev = self.seq.fetch_add(1, Ordering::AcqRel) + 1;
        if let Ok(mut slot) = self.latest_debounced.lock() {
            if slot.as_ref().is_none_or(|(cur_rev, _)| rev > *cur_rev) {
                *slot = Some((rev, snapshot));
            }
        }
        self.debounce_notify.notify_one();
        rev
    }

    // Assign revisions and enqueue synchronously while the caller still owns
    // the snapshot lock. Only capacity waits and acknowledgements are async.
    pub fn save_now(&self, snapshot: AppConfig) -> PersistFuture {
        self.save_now_internal(snapshot, false, None)
    }

    pub fn save_now_with_vault(&self, snapshot: AppConfig) -> PersistFuture {
        self.save_now_with_vault_for_epoch(snapshot, (self.auth_epoch)())
    }

    pub fn save_now_with_vault_for_epoch(
        &self,
        snapshot: AppConfig,
        expected_auth_epoch: u64,
    ) -> PersistFuture {
        self.save_now_internal(snapshot, true, Some(expected_auth_epoch))
    }

    fn save_now_internal(
        &self,
        snapshot: AppConfig,
        sync_vault: bool,
        expected_auth_epoch: Option<u64>,
    ) -> PersistFuture {
        let rev = self.seq.fetch_add(1, Ordering::AcqRel) + 1;
        let (ack, response) = oneshot::channel();
        self.submit(
            SaveRequest::Immediate {
                rev,
                snapshot,
                sync_vault,
                expected_auth_epoch,
                ack,
            },
            response,
            Duration::from_secs(5),
        )
    }

    fn submit(
        &self,
        request: SaveRequest,
        response: oneshot::Receiver<Result<(), String>>,
        timeout: Duration,
    ) -> PersistFuture {
        let tx = self.tx.clone();
        let pending = tx.try_send(request);
        Box::pin(async move {
            tokio::time::timeout(timeout, async {
                if let Err(e) = pending {
                    tx.send(e.into_inner())
                        .await
                        .map_err(|_| "ConfigSaver channel closed".to_string())?;
                }
                response
                    .await
                    .map_err(|_| "ConfigSaver task dropped ack".to_string())?
            })
            .await
            .map_err(|_| "ConfigSaver request timed out".to_string())?
        })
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
        let (ack, response) = oneshot::channel();
        self.submit(
            SaveRequest::Flush {
                final_snapshot: final_with_rev,
                ack,
            },
            response,
            timeout,
        )
        .await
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

impl ConfigPersistence for ConfigSaver {
    fn save_now_with_vault(&self, snapshot: AppConfig) -> PersistFuture {
        ConfigSaver::save_now_with_vault(self, snapshot)
    }
}

fn take_newer_debounced(
    slot: &Arc<Mutex<Option<(u64, AppConfig)>>>,
    last_persisted_rev: u64,
    current_pending_rev: Option<u64>,
) -> Option<(u64, AppConfig)> {
    let mut guard = slot.lock().ok()?;
    let (rev, snap) = guard.take()?;
    let min_rev = current_pending_rev
        .unwrap_or(last_persisted_rev)
        .max(last_persisted_rev);
    if rev > min_rev {
        Some((rev, snap))
    } else {
        None
    }
}

async fn persist_snapshot(
    path: &std::path::Path,
    snapshot: AppConfig,
    sync_vault: bool,
    sync_vault_enabled: bool,
    expected_auth_epoch: Option<u64>,
    auth_epoch_provider: &EpochProvider,
) -> Result<(), String> {
    if let Some(expected) = expected_auth_epoch {
        if (auth_epoch_provider)() != expected {
            return Err("Stale auth epoch; save aborted".to_string());
        }
    }
    let target = path.to_path_buf();
    let epoch_check = auth_epoch_provider.clone();
    tokio::task::spawn_blocking(move || {
        if let Some(expected) = expected_auth_epoch {
            if (epoch_check)() != expected {
                return Err("Stale auth epoch; save aborted".to_string());
            }
        }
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
    async fn flush_deadline_includes_backpressure() {
        let (tx, _rx) = mpsc::channel(1);
        let saver = ConfigSaver {
            tx,
            seq: Default::default(),
            auth_epoch: Arc::new(|| 0),
            latest_debounced: Default::default(),
            debounce_notify: Default::default(),
        };
        let _pending = saver.save_now(AppConfig::default());
        assert_eq!(saver.tx.capacity(), 0);
        let result = tokio::time::timeout(
            Duration::from_secs(1),
            saver.flush(None, Duration::from_millis(20)),
        )
        .await
        .unwrap();
        assert!(result.unwrap_err().contains("timed out"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn pairing_snapshot_queued_before_logout_cannot_overwrite_logout() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let epoch = Arc::new(AtomicU64::new(1));
        let reader = epoch.clone();
        let saver = ConfigSaver::spawn_to_path_with_epoch(
            path.clone(),
            Duration::ZERO,
            PlayerStateStore::new(80, false),
            Arc::new(move || reader.load(Ordering::Acquire)),
        );
        let mut stale = AppConfig::default();
        stale.state.volume = 12;
        let pairing = ConfigPersistence::save_now_with_vault(&saver, stale);
        epoch.store(2, Ordering::Release);
        let mut current = AppConfig::default();
        current.state.volume = 83;
        saver
            .save_now_with_vault_for_epoch(current, 2)
            .await
            .unwrap();
        assert!(pairing.await.is_err());
        assert_eq!(AppConfig::load_from_path(&path).unwrap().state.volume, 83);
    }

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
    async fn config_saver_saturated_queue_never_drops_latest_debounced_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let store = PlayerStateStore::new(80, false);
        let saver = ConfigSaver::spawn_to_path(path.clone(), Duration::from_millis(25), store);

        // Exceed SAVE_QUEUE_CAPACITY (128) in a tight synchronous burst; latest-wins slot must keep rev 1000.
        for i in 1..=1000u32 {
            let mut cfg = AppConfig::default();
            cfg.state.volume = if i == 1000 { 93 } else { (i % 90) as u8 };
            saver.schedule_save(cfg);
        }

        saver.flush(None, Duration::from_secs(2)).await.unwrap();
        let loaded = AppConfig::load_from_path(&path).unwrap();
        assert_eq!(loaded.state.volume, 93);
    }

    #[tokio::test]
    async fn config_saver_rejects_stale_auth_epoch_on_a_logout_b_race() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let store = PlayerStateStore::new(80, false);
        let live_epoch = Arc::new(AtomicU64::new(1));
        let saver = ConfigSaver::spawn_to_path_with_epoch(
            path.clone(),
            Duration::from_millis(20),
            store,
            {
                let e = live_epoch.clone();
                Arc::new(move || e.load(Ordering::Acquire))
            },
        );

        let mut cfg_b = AppConfig::default();
        cfg_b.state.volume = 88;
        live_epoch.store(3, Ordering::Release);
        saver.save_now_with_vault_for_epoch(cfg_b, 3).await.unwrap();

        // Late completion from login A (epoch 1) must be rejected by the writer without overwriting B.
        let mut cfg_stale_a = AppConfig::default();
        cfg_stale_a.state.volume = 11;
        let err = saver
            .save_now_with_vault_for_epoch(cfg_stale_a, 1)
            .await
            .unwrap_err();
        assert!(err.contains("Stale auth epoch"));

        let loaded = AppConfig::load_from_path(&path).unwrap();
        assert_eq!(loaded.state.volume, 88);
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
    #[tokio::test(flavor = "current_thread")]
    async fn newer_debounced_save_survives_older_immediate_save() {
        for delay in [Duration::ZERO, Duration::from_millis(20)] {
            verify_interleaved_saves(delay).await;
        }
    }

    async fn verify_interleaved_saves(delay: Duration) {
        use std::{
            future::Future,
            task::{Context, Poll, Waker},
            time::Duration,
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let saver =
            ConfigSaver::spawn_to_path(path.clone(), delay, PlayerStateStore::new(80, false));
        let mut older = AppConfig::default();
        older.state.volume = 10;
        let mut immediate = Box::pin(saver.save_now(older));
        assert!(matches!(
            immediate
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop())),
            Poll::Pending
        ));
        let mut newer = AppConfig::default();
        newer.state.volume = 91;
        saver.schedule_save(newer);
        immediate.await.unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            while !AppConfig::load_from_path(&path).is_ok_and(|cfg| cfg.state.volume == 91) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("newer snapshot was never persisted without a flush");
        assert_eq!(AppConfig::load_from_path(&path).unwrap().state.volume, 91);
    }
}
