use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use ytmd_core::{AppConfig, PlayerEvent, PlayerStateStore};

#[derive(Clone)]
pub struct ConfigSaver {
    tx: watch::Sender<Option<(u64, AppConfig)>>,
    seq: Arc<AtomicU64>,
}

impl ConfigSaver {
    pub fn spawn_default(store: PlayerStateStore) -> Self {
        Self::spawn_to_path(
            AppConfig::default_config_path(),
            Duration::from_millis(300),
            store,
        )
    }

    pub fn spawn_to_path(path: PathBuf, debounce: Duration, store: PlayerStateStore) -> Self {
        let (tx, mut rx) = watch::channel::<Option<(u64, AppConfig)>>(None);
        let seq = Arc::new(AtomicU64::new(0));
        tokio::spawn(async move {
            loop {
                if rx.changed().await.is_err() {
                    break;
                }
                if !debounce.is_zero() {
                    tokio::time::sleep(debounce).await;
                }
                let latest = {
                    let borrowed = rx.borrow_and_update();
                    borrowed.as_ref().map(|(_, cfg)| cfg.clone())
                };
                if let Some(snapshot) = latest {
                    let target = path.clone();
                    match tokio::task::spawn_blocking(move || snapshot.save_to_path(&target)).await
                    {
                        Ok(Ok(())) => {}
                        Ok(Err(e)) => {
                            tracing::warn!(error = %e, "Failed to persist config asynchronously");
                            store.emit(PlayerEvent::Error(format!("Error al guardar: {e}")));
                        }
                        Err(e) => {
                            tracing::warn!(error = %e, "Config saver task panicked");
                        }
                    }
                }
            }
        });
        Self { tx, seq }
    }

    pub fn schedule_save(&self, snapshot: AppConfig) {
        let id = self.seq.fetch_add(1, Ordering::AcqRel) + 1;
        let _ = self.tx.send(Some((id, snapshot)));
    }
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

        for vol in 10..=50u8 {
            let mut cfg = AppConfig::default();
            cfg.state.volume = vol;
            saver.schedule_save(cfg);
        }

        tokio::time::sleep(Duration::from_millis(160)).await;
        let loaded = AppConfig::load_from_path(&path).unwrap();
        assert_eq!(loaded.state.volume, 50);
    }
}
