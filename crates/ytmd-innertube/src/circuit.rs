use crate::ApiError;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const FAILURE_THRESHOLD: u8 = 3;
const COOLDOWN: Duration = Duration::from_secs(15);

#[derive(Default)]
struct State {
    failures: u8,
    until: Option<Instant>,
    probing: bool,
    generation: u64,
}

#[derive(Default, Clone)]
pub(crate) struct Circuits(Arc<Mutex<HashMap<String, State>>>);

pub(crate) struct Permit {
    circuits: Circuits,
    key: String,
    generation: u64,
    probe: bool,
}

impl Circuits {
    // Only internal API base paths and endpoint names are used as keys.
    pub(crate) fn enter(
        &self,
        base: &str,
        endpoint: &str,
        now: Instant,
    ) -> Result<Permit, ApiError> {
        let key = format!("{base}/{endpoint}");
        let mut states = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let state = states.entry(key.clone()).or_default();
        if let Some(until) = state.until {
            if now < until || state.probing {
                return Err(ApiError::CircuitOpen {
                    endpoint: endpoint.to_owned(),
                    retry_after_secs: until
                        .saturating_duration_since(now)
                        .as_secs_f64()
                        .ceil()
                        .max(1.0) as u64,
                });
            }
            state.probing = true;
        }
        Ok(Permit {
            circuits: self.clone(),
            key,
            generation: state.generation,
            probe: state.probing,
        })
    }
}

impl Permit {
    pub(crate) fn finish(self, error: Option<&ApiError>, now: Instant) {
        let mut states = self.circuits.0.lock().unwrap_or_else(|e| e.into_inner());
        let state = states.get_mut(&self.key).unwrap();
        if state.generation != self.generation {
            return;
        }
        let cooldown = match error {
            Some(ApiError::RateLimited {
                retry_after_secs, ..
            }) => Some(Duration::from_secs(
                retry_after_secs.unwrap_or(15).clamp(1, 300),
            )),
            Some(ApiError::ServerError {
                retry_after_secs: Some(seconds),
                ..
            }) if *seconds > 5 => Some(Duration::from_secs((*seconds).min(300))),
            Some(ApiError::Network { .. } | ApiError::ServerError { .. }) => {
                state.failures = state.failures.saturating_add(1);
                if self.probe || state.failures >= FAILURE_THRESHOLD {
                    Some(COOLDOWN)
                } else {
                    return;
                }
            }
            _ => {
                state.failures = 0;
                None
            }
        };
        if self.probe || cooldown.is_some() {
            state.generation = state.generation.wrapping_add(1);
            state.probing = false;
            state.until = cooldown.map(|delay| now + delay);
        }
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        if self.probe {
            // Cancellation of a half-open request must release the probe.
            let mut states = self.circuits.0.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(state) = states.get_mut(&self.key) {
                if state.generation == self.generation {
                    state.probing = false;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isolates_endpoints_and_allows_one_recovery_probe_even_after_cancellation() {
        let circuits = Circuits::default();
        let now = Instant::now();
        let enter = |t| circuits.enter("music", "browse", t);
        let stale = enter(now).unwrap();
        let error = ApiError::ServerError {
            endpoint: "browse".into(),
            status: 503,
            retry_after_secs: None,
        };
        for _ in 0..FAILURE_THRESHOLD {
            enter(now).unwrap().finish(Some(&error), now);
        }
        stale.finish(None, now);
        assert!(matches!(enter(now), Err(ApiError::CircuitOpen { .. })));
        assert!(circuits.enter("music", "player", now).is_ok());
        assert!(circuits.enter("other", "browse", now).is_ok());
        let later = now + COOLDOWN;
        let probe = enter(later).unwrap();
        assert!(enter(later).is_err());
        drop(probe);
        enter(later).unwrap().finish(Some(&error), later);
        assert!(enter(later).is_err());
        enter(later + COOLDOWN)
            .unwrap()
            .finish(None, later + COOLDOWN);
        assert!(enter(later + COOLDOWN).is_ok());
    }
}
