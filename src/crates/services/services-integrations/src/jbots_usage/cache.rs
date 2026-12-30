use super::{engine, run_query, Config, Outcome};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{watch, Mutex, Semaphore};
use tokio::task::AbortHandle;

pub(super) static QUERY_SLOTS: Semaphore = Semaphore::const_new(2);

pub(super) type Runtime = Arc<Mutex<State>>;

pub(super) fn runtime(root: std::path::PathBuf) -> Runtime {
    static ROOTS: LazyLock<std::sync::Mutex<HashMap<std::path::PathBuf, Runtime>>> =
        LazyLock::new(Default::default);
    ROOTS.lock().unwrap().entry(root).or_default().clone()
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Key(pub u64, pub u64);

pub(super) struct Row {
    pub key: Key,
    pub source_id: String,
    pub model_ids: Vec<String>,
    pub name: String,
    pub template: String,
    pub interval: u64,
    pub display: String,
    pub threshold: Option<f64>,
    pub blocked: Option<&'static str>,
}

#[derive(Default)]
pub(super) struct State {
    pub rows: Vec<Row>,
    pub bindings: Vec<(String, String, bool, Option<Key>)>,
    pub generation: Arc<()>,
    entries: HashMap<Key, Entry>,
}

#[derive(Default)]
struct Entry {
    job: Option<Job>,
    sample: Option<Sample>,
    fault: Option<Fault>,
    due: Option<Instant>,
    failures: u32,
}

struct Job {
    abort: AbortHandle,
    done: watch::Receiver<()>,
}

impl Drop for Entry {
    fn drop(&mut self) {
        if let Some(job) = &self.job {
            job.abort.abort();
        }
    }
}

struct Sample {
    items: Vec<Value>,
    at: u64,
    expires_at: u64,
    expires: Instant,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Fault {
    Auth,
    RateLimited,
    Unsupported,
    Failed,
}

impl Fault {
    pub(super) fn from_engine(error: &str) -> Self {
        match error {
            "auth" => Self::Auth,
            "rate_limited" => Self::RateLimited,
            "unsupported" => Self::Unsupported,
            _ => Self::Failed,
        }
    }

    pub(super) fn message(self) -> &'static str {
        match self {
            Self::Auth => "Usage authorization failed",
            Self::RateLimited => "Usage provider rate limited the request",
            Self::Unsupported => "This provider does not support usage queries",
            Self::Failed => "Usage query failed; check the script and provider settings",
        }
    }

    fn state(self) -> &'static str {
        match self {
            Self::Auth => "auth",
            Self::Unsupported => "unsupported",
            Self::RateLimited | Self::Failed => "failed",
        }
    }
}

impl State {
    pub(super) fn update(
        &mut self,
        rows: Vec<Row>,
        bindings: Vec<(String, String, bool, Option<Key>)>,
    ) {
        if self.bindings != bindings {
            self.generation = Arc::new(());
            self.bindings = bindings;
        }
        self.entries.retain(|key, _| {
            rows.iter()
                .any(|row| row.key == *key && row.blocked.is_none())
        });
        self.rows = rows;
    }

    pub(super) fn project(&self, keys: &[Key], remote: bool) -> Value {
        let now = Instant::now();
        Value::Array(
            self.rows
                .iter()
                .filter(|row| keys.contains(&row.key) && (!remote || row.blocked.is_none()))
                .map(|row| row.project(self.entries.get(&row.key), now))
                .collect(),
        )
    }

    pub(super) fn schedule(
        &mut self,
        runtime: &Runtime,
        key: Key,
        base_url: &str,
        api_key: &str,
        config: &Config,
        force: bool,
    ) -> Option<watch::Receiver<()>> {
        if !force && config.interval == 0 {
            return None;
        }
        let entry = self.entries.entry(key).or_default();
        if let Some(job) = &entry.job {
            if job.done.has_changed().is_ok() {
                return Some(job.done.clone());
            }
            entry.finish(
                Err(Fault::Failed),
                config.interval,
                Instant::now(),
                epoch_ms(),
            );
        }
        if entry.due.is_some_and(|until| until > Instant::now())
            && (!force || entry.fault == Some(Fault::RateLimited))
        {
            return None;
        }
        let (done, receiver) = watch::channel(());
        let ticket = receiver.clone();
        let runtime = runtime.clone();
        let base_url = base_url.to_owned();
        let api_key = api_key.to_owned();
        let config = config.clone();
        let job = tokio::spawn(async move {
            // The sender closes on completion or cancellation, even if the
            // caller that scheduled the refresh has already disconnected.
            let _done = done;
            let Ok(_slot) = QUERY_SLOTS.acquire().await else {
                return;
            };
            let owns = |entry: &Entry| {
                entry
                    .job
                    .as_ref()
                    .is_some_and(|job| job.done.same_channel(&ticket))
            };
            if !runtime.lock().await.entries.get(&key).is_some_and(owns) {
                return;
            }
            let result = run_query(
                engine::query(&base_url, &api_key, &config).await,
                &api_key,
                &config,
            );
            let mut state = runtime.lock().await;
            if let Some(entry) = state.entries.get_mut(&key).filter(|entry| owns(entry)) {
                entry.finish(result, config.interval, Instant::now(), epoch_ms());
            }
        });
        entry.job = Some(Job {
            abort: job.abort_handle(),
            done: receiver.clone(),
        });
        Some(receiver)
    }
}

impl Entry {
    fn finish(&mut self, result: Result<Outcome, Fault>, interval: u64, now: Instant, at: u64) {
        self.job = None;
        match result {
            Ok(outcome) => {
                self.failures = 0;
                self.fault = None;
                self.due = (interval != 0).then(|| now + Duration::from_secs(interval * 60));
                // Manual mode never schedules, but its last snapshot cannot be
                // used as a live balance indefinitely.
                let ttl = Duration::from_secs(if interval == 0 {
                    15 * 60
                } else {
                    interval * 60
                });
                self.sample = Some(Sample {
                    items: outcome.items,
                    at,
                    expires_at: at + ttl.as_millis() as u64,
                    expires: now + ttl,
                });
            }
            Err(fault) => {
                self.fault = Some(fault);
                self.failures = self.failures.saturating_add(1);
                let delay = match fault {
                    Fault::RateLimited => (60 << (self.failures - 1).min(4)).min(900),
                    Fault::Auth | Fault::Unsupported => (interval * 60).max(60),
                    Fault::Failed => (15 << (self.failures - 1).min(4)).min(240),
                };
                self.due = Some(now + Duration::from_secs(delay));
                // Keep only the last observation's dates; old balances aren't
                // presented after a failed attempt, even before their TTL.
                if let Some(sample) = &mut self.sample {
                    sample.items.clear();
                }
            }
        }
    }
}

impl Row {
    fn project(&self, entry: Option<&Entry>, now: Instant) -> Value {
        let sample = entry.and_then(|entry| entry.sample.as_ref());
        let fault = entry.and_then(|entry| entry.fault);
        let running = entry.is_some_and(|entry| entry.job.is_some());
        let state = if let Some(blocked) = self.blocked {
            blocked
        } else if let Some(fault) = fault {
            fault.state()
        } else if let Some(sample) = sample {
            if sample.expires > now {
                "ready"
            } else if running {
                "stale"
            } else {
                "expired"
            }
        } else {
            "pending"
        };
        let items = sample
            .filter(|_| state == "ready")
            .map_or(&[][..], |sample| &sample.items);
        let primary = match self.display.as_str() {
            "hide" => None,
            "auto" => items
                .iter()
                .position(|item| item["remaining"].is_number())
                .or_else(|| (!items.is_empty()).then_some(0)),
            display => display.parse::<usize>().ok().filter(|i| *i < items.len()),
        };
        let mut severity = "normal";
        if let Some(item) = primary.and_then(|i| items.get(i)) {
            if let Some(remaining) = item["remaining"].as_f64() {
                let percent = item["unit"].as_str() == Some("%");
                if percent && remaining < 10.0 {
                    severity = "critical";
                } else if percent && remaining < 20.0
                    || self.threshold.is_some_and(|min| remaining < min)
                {
                    severity = "warning";
                }
            }
        }
        json!({
            "sourceId": self.source_id,
            "modelIds": self.model_ids,
            "name": self.name,
            "template": self.template,
            "items": items,
            "primary": primary,
            "interval": self.interval,
            "observedAt": sample.map(|s| s.at),
            "expiresAt": sample.map(|s| s.expires_at),
            "state": state,
            "severity": severity,
        })
    }
}

fn epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row() -> Row {
        Row {
            key: Key(1, 1),
            source_id: "a".into(),
            model_ids: vec!["a".into()],
            name: "Provider".into(),
            template: "custom".into(),
            interval: 5,
            display: "auto".into(),
            threshold: None,
            blocked: None,
        }
    }

    #[test]
    fn zero_is_valid_and_stale_or_failed_are_never_balances() {
        let now = Instant::now();
        let mut entry = Entry::default();
        entry.finish(
            Ok(Outcome {
                items: vec![json!({"remaining": 0, "unit":"%"})],
                raw: String::new(),
            }),
            5,
            now,
            1000,
        );
        let row = row();
        let ready = row.project(Some(&entry), now);
        assert_eq!(ready["items"][0]["remaining"], 0);
        assert_eq!(ready["primary"], 0);
        assert_eq!(ready["severity"], "critical");
        assert_eq!(ready["expiresAt"], 301000);
        let expired = row.project(Some(&entry), now + Duration::from_secs(300));
        assert_eq!(expired["state"], "expired");
        assert_eq!(expired["items"], json!([]));
        entry.finish(Err(Fault::Auth), 5, now + Duration::from_secs(1), 2000);
        let failed = row.project(Some(&entry), now + Duration::from_secs(1));
        assert_eq!(failed["state"], "auth");
        assert_eq!(failed["items"], json!([]));
        assert_eq!(failed["observedAt"], 1000);
    }

    #[test]
    fn remote_projection_uses_the_same_balance_until_the_binding_is_blocked() {
        let mut state = State::default();
        let key = row().key;
        let mut entry = Entry::default();
        entry.finish(
            Ok(Outcome {
                items: vec![json!({"remaining": 29.21, "unit": "$"})],
                raw: "private response".into(),
            }),
            5,
            Instant::now(),
            epoch_ms(),
        );
        state.update(vec![row()], vec![]);
        state.entries.insert(key, entry);
        let remote = state.project(&[key], true);
        assert_eq!(remote, state.project(&[key], false));
        assert_eq!(remote[0]["items"][0]["remaining"], 29.21);
        assert!(!remote.to_string().contains("private response"));
        let mut blocked = row();
        blocked.blocked = Some("auth");
        state.update(vec![blocked], vec![]);
        assert_eq!(state.project(&[key], true), json!([]));
        assert_eq!(state.project(&[key], false)[0]["state"], "auth");
    }

    #[test]
    fn queued_work_coalesces_is_bounded_and_retires_without_network() {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(async {
                let _slot_a = QUERY_SLOTS.try_acquire().unwrap();
                let _slot_b = QUERY_SLOTS.try_acquire().unwrap();
                assert!(QUERY_SLOTS.try_acquire().is_err());
                let runtime = Runtime::default();
                let mut state = runtime.lock().await;
                let row = row();
                let key = row.key;
                state.update(vec![row], vec![]);
                let config = Config {
                    interval: 0,
                    ..Config::default()
                };
                assert!(state
                    .schedule(&runtime, key, "", "", &config, false)
                    .is_none());
                let mut first = state
                    .schedule(&runtime, key, "", "", &config, true)
                    .unwrap();
                let second = state
                    .schedule(&runtime, key, "", "", &config, true)
                    .unwrap();
                assert!(first.same_channel(&second));
                state.update(vec![], vec![]);
                drop(state);
                assert!(first.changed().await.is_err());
            });
    }

    #[test]
    fn rate_limit_delays_manual_and_automatic_retries() {
        let runtime = Runtime::default();
        let mut state = State::default();
        let key = Key(1, 1);
        let mut entry = Entry::default();
        let now = Instant::now();
        entry.finish(Err(Fault::RateLimited), 5, now, 1000);
        assert_eq!(entry.due, Some(now + Duration::from_secs(60)));
        entry.finish(Err(Fault::RateLimited), 5, now, 2000);
        assert_eq!(entry.due, Some(now + Duration::from_secs(120)));
        state.entries.insert(key, entry);
        let config = Config::default();
        assert!(state
            .schedule(&runtime, key, "", "", &config, true)
            .is_none());
        assert!(state
            .schedule(&runtime, key, "", "", &config, false)
            .is_none());
    }
}
